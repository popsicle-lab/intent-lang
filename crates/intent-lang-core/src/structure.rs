//! Structural checks for `intent check` (RFC: workflow-hardening D1/D2/D10).
//!
//! Z3 verifies that clauses are mutually consistent. It says nothing about
//! whether the file *models the domain's lifecycle at all* — a specification
//! made of disconnected boolean flags, with no goal claiming any of it, passes
//! verification while being useless as requirements. These checks close that
//! gap using plain AST structure (derivation lives in
//! `intent_lang_syntax::structure`).
//!
//! # Severity policy
//!
//! Only two findings are unconditional errors, because only they are
//! unambiguous defects:
//!
//! - `S0007` a single intent asserts two mutually exclusive next-states;
//! - `S0004` a state is unreachable **and** the file does have creation edges.
//!
//! Note that `S0004` weakens as entry points multiply — a state with its own
//! creation edge is trivially reachable — which is why `S0008` reports the
//! multiplicity itself rather than trusting reachability to catch it.
//!
//! Everything else is a warning by default and an error under `--strict`.
//! The reason is that the tool cannot distinguish a defect from a legitimate
//! modeling choice: a file may model only the middle of a lifecycle (creation
//! happens upstream), and a long-lived entity (`Active ↔ Frozen`) has no
//! terminal state by design. Reporting those as errors would push authors to
//! invent a fake bootstrap operation or a fake terminal state — corrupting the
//! requirements to satisfy the tool. Skills that want the strict reading ask
//! for it explicitly with `--strict`.

use std::collections::BTreeSet;

use intent_lang_syntax::ast::{Declaration, Program, SafetyDecl, Span};
use intent_lang_syntax::structure::{
    intents_without_example, lifecycle_enums, unclaimed_realizables, RealizableKind,
};

use crate::lifecycle::{machines_of, Basis, Machine, TransitionKind};
use crate::safety::SafetyConcern;
use crate::{DiagLevel, Diagnostic};

/// Summary of the structural checks, for `--format json` telemetry.
#[derive(Debug, Default, serde::Serialize)]
pub struct StructureSummary {
    pub unclaimed_intents: Vec<String>,
    pub unclaimed_safeties: Vec<String>,
    pub intents_without_example: Vec<String>,
    /// See [`crate::safety`]; over the whole program when a directory is
    /// checked.
    pub safety_concerns: Vec<SafetyConcern>,
    #[serde(flatten)]
    pub lifecycle: LifecycleSummary,
}

/// The lifecycle part of the summary (S0003–S0008).
#[derive(Debug, Default, serde::Serialize)]
pub struct LifecycleSummary {
    /// Enums carrying `@lifecycle` that were analyzed.
    pub lifecycles: Vec<String>,
    pub states_unreachable: Vec<String>,
    pub lifecycles_without_creation: Vec<String>,
    pub lifecycles_with_multiple_entries: Vec<String>,
    pub lifecycles_without_terminal: Vec<String>,
    pub states_trapped: Vec<String>,
    pub intents_with_conflicting_next_states: Vec<String>,
}

/// Which structural checks run on a file.
#[derive(Debug, Clone, Copy)]
pub struct StructureOptions {
    /// Upgrade the ambiguous findings (see module docs) to errors.
    pub strict: bool,
    /// S0001 per file. Off when checking a directory: goal claims are
    /// then resolved over the whole program.
    pub goal_claims: bool,
    /// Lifecycle checks per file, over enums declared in the first
    /// `own_from` declarations onward (imported enums are skipped: their
    /// transitions may live in other files). Off when checking a directory,
    /// where lifecycles are merged across files.
    pub lifecycles: bool,
    /// Index of the first declaration written in this file (declarations
    /// before it were brought in by `import`).
    pub own_from: usize,
}

impl StructureOptions {
    pub fn file(strict: bool) -> Self {
        Self {
            strict,
            goal_claims: true,
            lifecycles: true,
            own_from: 0,
        }
    }
}

/// Run every structural check. `strict` upgrades the ambiguous findings
/// (see module docs) from warning to error.
pub fn check_structure(program: &Program, strict: bool) -> (Vec<Diagnostic>, StructureSummary) {
    check_structure_with(program, StructureOptions::file(strict))
}

/// Run the structural checks selected by `opts`.
pub fn check_structure_with(
    program: &Program,
    opts: StructureOptions,
) -> (Vec<Diagnostic>, StructureSummary) {
    let strict = opts.strict;
    let mut diags = Vec::new();
    let mut summary = StructureSummary::default();
    let soft = if strict {
        DiagLevel::Error
    } else {
        DiagLevel::Warning
    };

    // ── Goal coverage (S0001) ──
    let unclaimed = if opts.goal_claims {
        unclaimed_realizables(program)
    } else {
        Vec::new()
    };
    for u in unclaimed {
        let kind = match u.kind {
            RealizableKind::Intent => {
                summary.unclaimed_intents.push(u.name.clone());
                "intent"
            }
            RealizableKind::Safety => {
                summary.unclaimed_safeties.push(u.name.clone());
                "safety"
            }
        };
        diags.push(Diagnostic {
            level: soft,
            code: "S0001".to_string(),
            message: format!("{kind} `{}` is not claimed by any goal", u.name),
            span: u.span,
            notes: vec![
                "no `goal` lists it in `realized_by` — either a goal forgot its \
                 realizer, or this rule exists without a stated purpose"
                    .to_string(),
            ],
        });
    }

    // ── Example coverage (S0002) ──
    //
    // `@asis` intents are exempt. They record what existing code already does,
    // so the authoritative examples are production data and existing tests,
    // harvested later by the acceptance step. Demanding one per intent at
    // modeling time leaves an agent two options — invent values, or never pass
    // the gate — and inventing them is worse than their absence. Measured on a
    // real reverse-modeled service: 100% of intents were `@asis` and 23 of 29
    // lacked an example, which drowned out the findings that actually
    // distinguish sound modeling from unsound.
    let asis: BTreeSet<&str> = program
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Intent(i)
                if crate::analysis::intent_lifecycle(i) == crate::analysis::Lifecycle::AsIs =>
            {
                Some(i.name.as_str())
            }
            _ => None,
        })
        .collect();

    for (name, span) in intents_without_example(program) {
        if asis.contains(name.as_str()) {
            continue;
        }
        summary.intents_without_example.push(name.clone());
        diags.push(Diagnostic {
            level: soft,
            code: "S0002".to_string(),
            message: format!("intent `{name}` has no `example` block"),
            span,
            notes: vec!["an example with real business values guards against \
                 formalization drift (Z3 substitutes it into every clause) and \
                 seeds acceptance data"
                .to_string()],
        });
    }

    // ── Safety parameter binding (S0010) ──
    //
    // A safety rule's parameters are free symbols bound by name (SPEC §4), so
    // an intent parameter of a type the rule speaks about, under a name no
    // parameter of that type has, is state the rule never constrains. The
    // intent still verifies green, so nothing else would report it. A
    // parameter the rule does name is not reported even when the intent lacks
    // the rule's other parameters: renaming cannot attach that rule.
    let safeties: Vec<&SafetyDecl> = program
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Safety(s) => Some(s),
            _ => None,
        })
        .collect();
    for d in &program.declarations {
        let Declaration::Intent(intent) = &d.node else {
            continue;
        };
        for safety in &safeties {
            for p in &intent.params {
                let speaks_about_type = safety.params.iter().any(|sp| sp.ty == p.ty);
                let binds = safety
                    .params
                    .iter()
                    .any(|sp| sp.name == p.name && sp.ty == p.ty);
                if !speaks_about_type || binds {
                    continue;
                }
                diags.push(Diagnostic {
                    level: soft,
                    code: "S0010".to_string(),
                    message: format!(
                        "safety `{}` does not cover parameter `{}: {}` of intent `{}`",
                        safety.name, p.name, p.ty, intent.name
                    ),
                    span: d.span.clone(),
                    notes: vec![format!(
                        "safety parameters bind by name: `{}({})` governs only an intent that \
                         declares all of them, and only those parameters. Name the parameter \
                         as the safety does if the rule should hold for it",
                        safety.name,
                        safety
                            .params
                            .iter()
                            .map(|sp| format!("{}: {}", sp.name, sp.ty))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )],
                });
            }
        }
    }

    // ── Lifecycle checks (S0003–S0007) ──
    if opts.lifecycles {
        let own = Program {
            declarations: program.declarations[opts.own_from.min(program.declarations.len())..]
                .to_vec(),
        };
        let machines = machines_of(program);
        for enum_name in lifecycle_enums(&own) {
            let span = enum_span(program, &enum_name).unwrap_or(Span::new(0, 0));
            let over: Vec<&Machine> = machines
                .iter()
                .filter(|m| m.state_enum.name == enum_name)
                .collect();
            check_lifecycle(
                &over,
                &enum_name,
                span,
                soft,
                &mut diags,
                &mut summary.lifecycle,
            );
        }
    }

    (diags, summary)
}

/// Lifecycle checks (S0003–S0008) for the machines over one `@lifecycle`
/// enum: one per field of that type. `span` is the enum's declaration.
///
/// A question the clauses leave open (a target not named, a source mixed
/// with other conditions) makes the answers that depend on it unknown, and
/// unknown is not reported as a defect.
pub fn check_lifecycle(
    machines: &[&Machine],
    enum_name: &str,
    span: Span,
    soft: DiagLevel,
    diags: &mut Vec<Diagnostic>,
    summary: &mut LifecycleSummary,
) {
    summary.lifecycles.push(enum_name.to_string());
    let alive: Vec<&&Machine> = machines
        .iter()
        .filter(|m| !m.transitions.is_empty())
        .collect();
    if alive.is_empty() {
        diags.push(Diagnostic {
            level: soft,
            code: "S0003".to_string(),
            message: format!("`@lifecycle enum {enum_name}` drives no transition"),
            span,
            notes: vec![
                "no intent pairs `require x == Variant` with `ensure x' == Variant` \
                 over this enum — the declared lifecycle is inert"
                    .to_string(),
            ],
        });
        return;
    }
    for m in &alive {
        // One field is the usual case; then the enum's name says it all.
        let name = if alive.len() == 1 {
            enum_name.to_string()
        } else {
            format!("{enum_name} ({})", m.id)
        };
        machine_diags(m, &name, &span, soft, diags, summary);
    }
}

fn machine_diags(
    m: &Machine,
    name: &str,
    span: &Span,
    soft: DiagLevel,
    diags: &mut Vec<Diagnostic>,
    summary: &mut LifecycleSummary,
) {
    let mut report = |level, code: &str, message: String, note: String| {
        diags.push(Diagnostic {
            level,
            code: code.to_string(),
            message,
            span: span.clone(),
            notes: vec![note],
        });
    };

    // S0007: mirrors the verifier's V0020 at the structural level.
    for (intent, targets) in m.conflicts() {
        summary
            .intents_with_conflicting_next_states
            .push(intent.to_string());
        report(
            DiagLevel::Error,
            "S0007",
            format!(
                "intent `{intent}` unconditionally asserts several `{name}` next-states at once: {}",
                targets.join(", ")
            ),
            "these ensures can never hold together. If the source \
             requirement really does state both, leave them and let \
             stakeholders decide — do not silently pick one"
                .to_string(),
        );
    }

    if m.initial.basis == Basis::None {
        summary.lifecycles_without_creation.push(name.to_string());
        report(
            soft,
            "S0003",
            format!("`{name}` has no creation edge"),
            "every intent touching this lifecycle requires a source state, so nothing can \
             enter it and reachability cannot be decided. Add a bootstrap intent that sets \
             the initial state without requiring one, or, if creation happens outside these \
             files, say where life starts with `@lifecycle(initial: State)`"
                .to_string(),
        );
    }

    // S0008: a lifecycle with several entry points. Found on real data, where
    // it separated every soundly modeled lifecycle (exactly one creation edge)
    // from every broken one (two and three). It is the one machine-visible form
    // of the boolean-flag anti-pattern: when an intent asserts `phase' == X` but
    // sources its precondition from a flag rather than from `phase`, the edge
    // loses its origin and shows up as a second way to bring the entity into
    // existence — including, in the case that surfaced this, directly into the
    // terminal state.
    let entries = m.undeclared_entries();
    let mut entered: BTreeSet<&str> = entries.iter().map(|(s, _)| *s).collect();
    if m.initial.basis == Basis::Declared {
        entered.extend(m.initial.states.iter().map(String::as_str));
    }
    if entered.len() > 1 && !entries.is_empty() {
        summary
            .lifecycles_with_multiple_entries
            .push(name.to_string());
        let states: Vec<&str> = entered.iter().copied().collect();
        let intents: BTreeSet<&str> = entries.iter().map(|(_, i)| *i).collect();
        report(
            soft,
            "S0008",
            format!(
                "`{name}` has {} entry points: {}",
                states.len(),
                states.join(", ")
            ),
            format!(
                "these intents set `{name}` without requiring a source state: \
                 {}. Usually one of them means \"continue from the previous phase\" \
                 but tests a boolean flag instead of the phase itself, which cuts \
                 the chain and makes the unreachable-state check vacuous. If the \
                 lifecycle genuinely has several entry points — an entity created \
                 either by signup or by import — name them all with \
                 `@lifecycle(initial: A, initial: B)`",
                intents.into_iter().collect::<Vec<_>>().join(", ")
            ),
        );
    }

    for state in m.unreachable() {
        summary.states_unreachable.push(format!("{name}::{state}"));
        report(
            DiagLevel::Error,
            "S0004",
            format!("`{name}::{state}` is unreachable from creation"),
            "the lifecycle has creation edges but no path reaches this state — \
             either an operation is missing, or the variant is dead"
                .to_string(),
        );
    }

    let undecided = m
        .transitions
        .iter()
        .any(|t| t.kind == TransitionKind::Undetermined);
    if m.terminal.basis == Basis::None && !undecided {
        summary.lifecycles_without_terminal.push(name.to_string());
        report(
            soft,
            "S0005",
            format!("`{name}` has no terminal state"),
            "every state has an outgoing transition, so the lifecycle never \
             ends. Legitimate for long-lived entities (e.g. Active ↔ Frozen)"
                .to_string(),
        );
    }

    let trapped = m.trapped();
    if !trapped.is_empty() {
        for state in &trapped {
            summary.states_trapped.push(format!("{name}::{state}"));
        }
        report(
            soft,
            "S0006",
            format!(
                "`{name}` states cannot reach any terminal state: {}",
                trapped.join(", ")
            ),
            "the entity can get trapped in a cycle and never complete its lifecycle".to_string(),
        );
    }
}

fn enum_span(program: &Program, name: &str) -> Option<Span> {
    program.declarations.iter().find_map(|d| match &d.node {
        Declaration::Enum(e) if e.name == name => Some(d.span.clone()),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> Program {
        intent_lang_syntax::parse(src).expect("parse")
    }

    fn codes(src: &str, strict: bool) -> Vec<(String, DiagLevel)> {
        let (diags, _) = check_structure(&parse(src), strict);
        diags.into_iter().map(|d| (d.code, d.level)).collect()
    }

    const CLEAN: &str = r#"
        @lifecycle
        enum S { Draft, Done }
        type Doc { status: S }
        goal "docs get published" { realized_by: [Create, Finish] }
        intent Create(d: Doc) { ensure d.status' == Draft }
        intent Finish(d: Doc) {
          require d.status == Draft else reject
          ensure d.status' == Done
        }
        example Create "new draft" { given: { d.status: Done } expect: { d.status': Draft } }
        example Finish "publish" { given: { d.status: Draft } expect: { d.status': Done } }
    "#;

    #[test]
    fn clean_program_has_no_findings_even_under_strict() {
        assert!(codes(CLEAN, true).is_empty());
    }

    #[test]
    fn no_lifecycle_means_no_state_machine_findings() {
        // Transfer-style domain: no lifecycle at all is the correct model,
        // so the tool must stay silent about state machines.
        let src = r#"
            type Account { balance: Int }
            goal "money is conserved" { realized_by: [Transfer] }
            intent Transfer(a: Account) {
              require funds: a.balance >= 10 else reject
              ensure debit: a.balance' == a.balance - 10
            }
            example Transfer "ten" { given: { a.balance: 30 } expect: { a.balance': 20 } }
        "#;
        assert!(codes(src, true).is_empty());
    }

    #[test]
    fn unclaimed_intent_is_warning_by_default_error_under_strict() {
        let src = r#"
            type A { x: Int }
            intent Lonely(a: A) { ensure a.x' == a.x + 1 }
            example Lonely "bump" { given: { a.x: 1 } expect: { a.x': 2 } }
        "#;
        assert_eq!(
            codes(src, false),
            vec![("S0001".into(), DiagLevel::Warning)]
        );
        assert_eq!(codes(src, true), vec![("S0001".into(), DiagLevel::Error)]);
    }

    /// A safety rule binds its parameters by name, so an intent parameter of
    /// the same type under another name escapes it while the intent still
    /// verifies green.
    #[test]
    fn safety_parameters_of_another_name_are_reported() {
        const PAY: &str = "safety PayRule(o: Order) { invariant o.pay >= 0 }";
        const PAIR: &str = "safety PairRule(o: Order, f: Flag) { invariant f.on ==> o.pay > 0 }";
        let cases = [
            ("same name", PAY, "o: Order", false, vec![]),
            (
                "other name",
                PAY,
                "order: Order",
                false,
                vec![(
                    DiagLevel::Warning,
                    "safety `PayRule` does not cover parameter `order: Order` of intent `Charge`",
                )],
            ),
            (
                "second parameter of the type",
                PAY,
                "o: Order, refund: Order",
                false,
                vec![(
                    DiagLevel::Warning,
                    "safety `PayRule` does not cover parameter `refund: Order` of intent `Charge`",
                )],
            ),
            (
                "other name under strict",
                PAY,
                "order: Order",
                true,
                vec![(
                    DiagLevel::Error,
                    "safety `PayRule` does not cover parameter `order: Order` of intent `Charge`",
                )],
            ),
            ("unrelated type", PAY, "f: Flag", false, vec![]),
            // Renaming cannot attach `PairRule`: the intent has no `f`.
            (
                "named parameter of a rule over two",
                PAIR,
                "o: Order",
                false,
                vec![],
            ),
            (
                "other name for a rule over two",
                PAIR,
                "order: Order",
                false,
                vec![(
                    DiagLevel::Warning,
                    "safety `PairRule` does not cover parameter `order: Order` of intent `Charge`",
                )],
            ),
        ];
        for (case, safety, params, strict, expected) in cases {
            let src = format!(
                r#"
                type Order {{ amount: Int  pay: Int }}
                type Flag {{ on: Bool }}
                {safety}
                intent Charge({params}) {{ require true }}
                "#
            );
            let (diags, _) = check_structure(&parse(&src), strict);
            let found: Vec<(DiagLevel, String)> = diags
                .into_iter()
                .filter(|d| d.code == "S0010")
                .map(|d| (d.level, d.message))
                .collect();
            let expected: Vec<(DiagLevel, String)> = expected
                .into_iter()
                .map(|(level, message)| (level, message.to_string()))
                .collect();
            assert_eq!(found, expected, "{case}");
        }
    }

    /// The shape that surfaced S0008: a four-state lifecycle whose middle
    /// transitions test boolean flags instead of the phase, so two of them look
    /// like ways to create the entity — one of them straight into the last state.
    const SEVERED_CHAIN: &str = r#"
        @lifecycle
        enum CleanPhase { Initial, DevicesResolved, LabelsProcessed, CleanCompleted }
        type Ctx { phase: CleanPhase  devicesFound: Bool  externalOk: Bool }
        goal "clean completes" { realized_by: [Bootstrap, Parse, Labels, Complete] }
        @asis
        intent Bootstrap(c: Ctx) { ensure i: c.phase' == Initial }
        @asis
        intent Parse(c: Ctx) {
          require from: c.phase == Initial else reject
          ensure p: c.phase' == DevicesResolved
        }
        @asis
        intent Labels(c: Ctx) {
          require found: c.devicesFound else reject
          ensure l: c.phase' == LabelsProcessed
        }
        @asis
        intent Complete(c: Ctx) {
          require ok: c.externalOk else reject
          ensure d: c.phase' == CleanCompleted
        }
    "#;

    #[test]
    fn severed_lifecycle_chain_reports_multiple_entry_points() {
        let (diags, summary) = check_structure(&parse(SEVERED_CHAIN), false);
        let s0008: Vec<&Diagnostic> = diags.iter().filter(|d| d.code == "S0008").collect();
        assert_eq!(s0008.len(), 1, "got: {diags:?}");
        assert!(
            s0008[0].message.contains("3 entry points"),
            "the count is the signal: {}",
            s0008[0].message
        );
        assert_eq!(
            summary.lifecycle.lifecycles_with_multiple_entries,
            vec!["CleanPhase".to_string()]
        );
        // The point of the check: reachability sees nothing wrong here, because
        // each severed state carries its own creation edge.
        assert!(summary.lifecycle.states_unreachable.is_empty());
    }

    #[test]
    fn multiple_entry_points_are_a_warning_by_default() {
        let (diags, _) = check_structure(&parse(SEVERED_CHAIN), false);
        let d = diags.iter().find(|d| d.code == "S0008").unwrap();
        assert_eq!(d.level, DiagLevel::Warning);

        let (strict, _) = check_structure(&parse(SEVERED_CHAIN), true);
        let d = strict.iter().find(|d| d.code == "S0008").unwrap();
        assert_eq!(d.level, DiagLevel::Error);
    }

    #[test]
    fn a_single_entry_point_is_not_reported() {
        let src = r#"
            @lifecycle
            enum P { Start, Middle, End }
            type Ctx { phase: P }
            goal "flows" { realized_by: [Boot, Advance, Finish] }
            @asis
            intent Boot(c: Ctx) { ensure i: c.phase' == Start }
            @asis
            intent Advance(c: Ctx) {
              require f: c.phase == Start else reject
              ensure m: c.phase' == Middle
            }
            @asis
            intent Finish(c: Ctx) {
              require f: c.phase == Middle else reject
              ensure e: c.phase' == End
            }
        "#;
        let (diags, summary) = check_structure(&parse(src), true);
        assert!(diags.is_empty(), "got: {diags:?}");
        assert!(summary
            .lifecycle
            .lifecycles_with_multiple_entries
            .is_empty());
    }

    #[test]
    fn asis_intents_are_exempt_from_the_example_requirement() {
        let src = r#"
            type A { x: Int }
            goal "g" { realized_by: [Legacy, Promised] }
            @asis
            intent Legacy(a: A) { ensure a.x' == a.x + 1 }
            @tobe
            intent Promised(a: A) { ensure a.x' == a.x + 2 }
        "#;
        let (diags, summary) = check_structure(&parse(src), true);
        assert_eq!(
            summary.intents_without_example,
            vec!["Promised".to_string()]
        );
        assert!(
            diags.iter().all(|d| !d.message.contains("Legacy")),
            "an @asis intent records existing behaviour; its examples come from \
             production data, not from the modeling session"
        );
    }

    #[test]
    fn missing_example_is_warning_by_default() {
        let src = r#"
            type A { x: Int }
            goal "g" { realized_by: [Op] }
            intent Op(a: A) { ensure a.x' == a.x + 1 }
        "#;
        assert_eq!(
            codes(src, false),
            vec![("S0002".into(), DiagLevel::Warning)]
        );
    }

    #[test]
    fn missing_creation_edge_is_warning_not_error() {
        // Modeling only the middle of a lifecycle is legitimate; forcing an
        // error here would push authors to invent a fake bootstrap intent.
        let src = r#"
            @lifecycle
            enum S { Open, Done }
            type Doc { status: S }
            goal "g" { realized_by: [Finish] }
            intent Finish(d: Doc) {
              require d.status == Open else reject
              ensure d.status' == Done
            }
            example Finish "f" { given: { d.status: Open } expect: { d.status': Done } }
        "#;
        let default = codes(src, false);
        assert!(default.contains(&("S0003".into(), DiagLevel::Warning)));
        assert!(default.iter().all(|(_, l)| *l == DiagLevel::Warning));
        assert!(codes(src, true).iter().all(|(_, l)| *l == DiagLevel::Error));
    }

    #[test]
    fn unreachable_state_is_error_even_without_strict() {
        let src = r#"
            @lifecycle
            enum S { Draft, Orphan, Done }
            type Doc { status: S }
            goal "g" { realized_by: [Create, Finish, Leave] }
            intent Create(d: Doc) { ensure d.status' == Draft }
            intent Finish(d: Doc) {
              require d.status == Draft else reject
              ensure d.status' == Done
            }
            intent Leave(d: Doc) {
              require d.status == Orphan else reject
              ensure d.status' == Done
            }
            example Create "c" { given: { d.status: Done } expect: { d.status': Draft } }
            example Finish "f" { given: { d.status: Draft } expect: { d.status': Done } }
            example Leave "l" { given: { d.status: Orphan } expect: { d.status': Done } }
        "#;
        assert!(codes(src, false).contains(&("S0004".into(), DiagLevel::Error)));
    }

    #[test]
    fn self_contradictory_transition_is_error_even_without_strict() {
        let src = r#"
            @lifecycle
            enum S { Open, Closed, Exception }
            type Doc { status: S }
            goal "g" { realized_by: [Close] }
            intent Close(d: Doc) {
              require d.status == Open else reject
              ensure a: d.status' == Closed
              ensure b: d.status' == Exception
            }
            example Close "c" { given: { d.status: Open } expect: { d.status': Closed } }
        "#;
        assert!(codes(src, false).contains(&("S0007".into(), DiagLevel::Error)));
    }

    #[test]
    fn summary_records_lifecycles_for_telemetry() {
        let (_, summary) = check_structure(&parse(CLEAN), false);
        assert_eq!(summary.lifecycle.lifecycles, vec!["S".to_string()]);
        assert!(summary.unclaimed_intents.is_empty());
    }
}
