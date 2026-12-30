//! Operations that can break a `safety` rule without the verifier noticing.
//!
//! `intent check` proves a rule for the operations of its own file that
//! declare the rule's parameters by name. An operation in another file, or
//! with another parameter name, changes the same kind of object unchecked.
//! And where a rule is proved, an operation may still change a field the rule
//! depends on without saying to what (`modifies d.estop` with no `ensure`):
//! the rule survives, the emergency stop may not.
//!
//! Objects are matched by the declared type of a parameter, fields by what
//! the operation may modify. An operation that modifies no field the rule
//! speaks of is never reported.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use intent_lang_syntax::ast::*;
use serde::Serialize;

use crate::analysis::{expr_executability, intent_lifecycle, Executability, Lifecycle};
use crate::condition::{negate, rewrite};
use crate::program::ResolvedFile;
use crate::smt::{solve_constraints_within, state_values, SatOutcome, SolverLimits, StateValue};
use crate::vcgen::{
    collect_primed_paths, collect_unprimed_paths, frame_equalities_for, intent_frame,
    invariant_assumption, invariant_goal, path_to_expr, safety_applies_to, SmtDecl, VcKind,
    VerificationCondition,
};
use crate::{DiagLevel, Diagnostic};

#[derive(Debug, Clone, Serialize)]
pub struct SafetyConcern {
    pub intent: String,
    /// `<Safety>/invariant[i]`.
    pub rule: String,
    pub outcome: Outcome,
    /// Fields of the operation's parameters the rule depends on and the
    /// operation may modify.
    pub fields: Vec<String>,
    /// Those of `fields` no `ensure` says anything about.
    pub undescribed: Vec<String>,
    /// Parameters of the rule the operation has no object for. The rule
    /// cannot be judged for the operation alone then.
    pub unmatched: Vec<String>,
    /// A run of the operation that breaks the rule.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<Vec<StateValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// The rule holds afterwards, but the operation does not say what becomes
    /// of a field it depends on.
    Undescribed,
    /// Some outcomes the operation allows break the rule.
    MayViolate,
    /// Every outcome does, from some state.
    Violates,
    Undetermined,
}

/// Bounds one question; see [`SolverLimits::resources`].
const LIMITS: SolverLimits = SolverLimits {
    timeout_ms: 5_000,
    resources: Some(2_000_000),
};

/// Declared `(file, name)` of a type, or of an enum with one of its variants.
type TypeId<'a> = (&'a Path, &'a str);

struct View<'a> {
    file: &'a ResolvedFile,
    types: HashMap<&'a str, TypeId<'a>>,
    /// resolved variant → (enum, declared variant), and back.
    variants: HashMap<&'a str, (TypeId<'a>, &'a str)>,
    resolved: HashMap<(TypeId<'a>, &'a str), &'a str>,
}

impl<'a> View<'a> {
    fn new(file: &'a ResolvedFile) -> Self {
        let own = file.own_decls().iter().filter_map(|d| match &d.node {
            Declaration::Type(t) => Some(t.name.as_str()),
            Declaration::Enum(e) => Some(e.name.as_str()),
            _ => None,
        });
        let foreign = file
            .foreign
            .iter()
            .map(|s| (s.canonical.as_str(), (s.module.as_path(), s.name.as_str())));
        let variants: Vec<(&str, (TypeId, &str))> = file
            .enums
            .iter()
            .flat_map(|e| {
                let id = (e.module.as_path(), e.name.as_str());
                e.variants
                    .iter()
                    .map(move |(v, c)| (c.as_str(), (id, v.as_str())))
            })
            .collect();
        View {
            file,
            types: own
                .map(|n| (n, (file.path.as_path(), n)))
                .chain(foreign)
                .collect(),
            resolved: variants.iter().map(|(c, v)| (*v, *c)).collect(),
            variants: variants.into_iter().collect(),
        }
    }

    fn type_of(&self, p: &'a Param) -> Option<TypeId<'a>> {
        match &p.ty {
            TypeExpr::Named(n) => self.types.get(n.as_str()).copied(),
            _ => None,
        }
    }
}

/// Every concern about the intents of `files`, with the index of the file and
/// the intent's position. `@asis` intents are not judged.
pub fn check_safety(files: &[ResolvedFile]) -> Vec<(usize, Span, SafetyConcern)> {
    let views: Vec<View> = files.iter().map(View::new).collect();
    let rules: Vec<(usize, &SafetyDecl)> = files
        .iter()
        .enumerate()
        .flat_map(|(i, f)| f.own_decls().iter().map(move |d| (i, d)))
        .filter_map(|(i, d)| match &d.node {
            Declaration::Safety(s) => Some((i, s)),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for (i, view) in views.iter().enumerate() {
        for d in view.file.own_decls() {
            let Declaration::Intent(intent) = &d.node else {
                continue;
            };
            if intent_lifecycle(intent) == Lifecycle::AsIs {
                continue;
            }
            for (r, rule) in &rules {
                let proved = *r == i && safety_applies_to(&rule.params, intent);
                for (n, invariant) in rule.invariants.iter().enumerate() {
                    let concern = Pair {
                        view,
                        intent,
                        rule_view: &views[*r],
                        rule,
                        invariant,
                        id: format!("{}/invariant[{n}]", rule.name),
                        proved,
                    }
                    .concern();
                    out.extend(concern.map(|c| (i, d.span.clone(), c)));
                }
            }
        }
    }
    out
}

struct Pair<'a> {
    view: &'a View<'a>,
    intent: &'a IntentDecl,
    rule_view: &'a View<'a>,
    rule: &'a SafetyDecl,
    invariant: &'a Spanned<Expr>,
    id: String,
    /// The verifier proves the rule for this intent.
    proved: bool,
}

impl Pair<'_> {
    fn concern(&self) -> Option<SafetyConcern> {
        let mut worst: Option<SafetyConcern> = None;
        for binding in self.bindings() {
            let found = self.concern_for(&binding);
            let rank = |c: &SafetyConcern| match c.outcome {
                Outcome::Violates => 3,
                Outcome::MayViolate => 2,
                Outcome::Undetermined => 1,
                Outcome::Undescribed => 0,
            };
            if let Some(c) = found {
                if worst.as_ref().is_none_or(|w| rank(&c) > rank(w)) {
                    worst = Some(c);
                }
            }
        }
        worst
    }

    /// Ways to see the rule's parameters in the operation's: each to a
    /// different one of the same type, or to none if there is none left.
    /// Only the identity when the verifier applies the rule.
    fn bindings(&self) -> Vec<BTreeMap<&str, Option<&str>>> {
        if self.proved {
            let same = self.rule.params.iter();
            return vec![same
                .map(|p| (p.name.as_str(), Some(p.name.as_str())))
                .collect()];
        }
        let mut out: Vec<BTreeMap<&str, Option<&str>>> = vec![BTreeMap::new()];
        for p in &self.rule.params {
            let id = self.rule_view.type_of(p);
            let candidates: Vec<&str> = self
                .intent
                .params
                .iter()
                .filter(|q| id.is_some() && self.view.type_of(q) == id)
                .map(|q| q.name.as_str())
                .collect();
            out = out
                .into_iter()
                .flat_map(|b| {
                    let free: Vec<Option<&str>> = candidates
                        .iter()
                        .filter(|c| !b.values().any(|v| *v == Some(**c)))
                        .map(|c| Some(*c))
                        .collect();
                    let choices = if free.is_empty() { vec![None] } else { free };
                    choices.into_iter().map(move |c| {
                        let mut b = b.clone();
                        b.insert(p.name.as_str(), c);
                        b
                    })
                })
                .collect();
            // A rule over many objects of one type; the first few tell.
            out.truncate(24);
        }
        out
    }

    fn concern_for(&self, binding: &BTreeMap<&str, Option<&str>>) -> Option<SafetyConcern> {
        let expr = self.in_terms_of_intent(binding);
        let mut paths = BTreeSet::new();
        collect_primed_paths(&expr, &mut paths);
        collect_unprimed_paths(&expr, &mut paths);
        let objects: BTreeSet<&str> = binding.values().flatten().copied().collect();
        paths.retain(|p| {
            p.split_once('.')
                .is_some_and(|(root, _)| objects.contains(root))
        });
        let frame = intent_frame(self.intent);
        let fields: Vec<String> = paths
            .iter()
            .filter(|p| match &frame {
                Some(f) => f.iter().any(|m| {
                    m == *p || p.starts_with(&format!("{m}.")) || m.starts_with(&format!("{p}."))
                }),
                None => true,
            })
            .cloned()
            .collect();
        if fields.is_empty() {
            return None;
        }
        let mut described = BTreeSet::new();
        for c in &self.intent.clauses {
            if c.node.kind == ClauseKind::Ensure {
                collect_primed_paths(&c.node.expr, &mut described);
            }
        }
        let undescribed: Vec<String> = fields
            .iter()
            .filter(|f| !described.contains(*f))
            .cloned()
            .collect();
        let unmatched: Vec<String> = binding
            .iter()
            .filter(|(_, to)| to.is_none())
            .map(|(p, _)| p.to_string())
            .collect();
        let concern = |outcome, example, reason: Option<String>| {
            Some(SafetyConcern {
                intent: self.intent.name.clone(),
                rule: self.id.clone(),
                outcome,
                fields: fields.clone(),
                undescribed: undescribed.clone(),
                unmatched: unmatched.clone(),
                example,
                reason,
            })
        };
        let hint = || {
            if undescribed.is_empty() {
                None
            } else {
                concern(Outcome::Undescribed, None, None)
            }
        };
        // Then `intent check` has its own verdict on the rule.
        if self.proved {
            return hint();
        }
        if !unmatched.is_empty() {
            let reason = format!(
                "the rule also speaks about `{}`, which the operation does not have",
                unmatched.join("`, `")
            );
            return concern(Outcome::Undetermined, None, Some(reason));
        }
        match self.solve(&expr) {
            Ok(None) => hint(),
            Ok(Some((outcome, example))) => {
                let shown = |v: &StateValue| paths.contains(&v.path) || v.pre != v.post;
                let example = example.into_iter().filter(shown).collect();
                concern(outcome, Some(example), None)
            }
            Err(reason) => concern(Outcome::Undetermined, None, Some(reason)),
        }
    }

    /// The rule with its parameters and enum values named as in the intent's
    /// file.
    fn in_terms_of_intent(&self, binding: &BTreeMap<&str, Option<&str>>) -> Spanned<Expr> {
        rewrite(self.invariant, &|node| {
            let Expr::Ident(n) = node else { return None };
            let renamed = match binding.get(n.as_str()) {
                Some(Some(p)) => p.to_string(),
                Some(None) => n.clone(),
                None => self
                    .rule_view
                    .variants
                    .get(n.as_str())
                    .and_then(|v| self.view.resolved.get(v))
                    .map_or_else(|| n.clone(), |v| v.to_string()),
            };
            Some(Spanned::new(
                Expr::Ident(renamed),
                self.invariant.span.clone(),
            ))
        })
    }

    /// Does the operation keep the rule? `Ok(None)` if so.
    #[allow(clippy::type_complexity)]
    fn solve(&self, rule: &Spanned<Expr>) -> Result<Option<(Outcome, Vec<StateValue>)>, String> {
        let prog = &self.view.file.program;
        let clauses = self.intent.clauses.iter().map(|c| &c.node.expr);
        if clauses
            .chain([rule])
            .any(|e| expr_executability(prog, e) == Executability::Manual)
        {
            return Err("quantified clauses are not judged here".to_string());
        }
        let mut assumes = Vec::new();
        for c in &self.intent.clauses {
            match c.node.kind {
                ClauseKind::Require | ClauseKind::Ensure => assumes.push(c.node.expr.clone()),
                ClauseKind::Invariant => {
                    assumes.extend(invariant_assumption(&c.node.expr));
                    assumes.push(invariant_goal(&c.node.expr));
                }
            }
        }
        assumes.extend(frame_equalities_for(prog, self.intent));
        assumes.extend(invariant_assumption(rule));
        let goal = invariant_goal(rule);
        let shell = VerificationCondition {
            name: format!("{} keeps {}", self.intent.name, self.id),
            kind: VcKind::Intent,
            declarations: self
                .intent
                .params
                .iter()
                .map(|p| SmtDecl::DeclareConst(p.name.clone(), p.ty.clone()))
                .collect(),
            assumes: Vec::new(),
            goals: Vec::new(),
            safety_rules: Vec::new(),
            unsupported: None,
        };
        let ask = |extra: Vec<Spanned<Expr>>| {
            let mut cs = assumes.clone();
            cs.extend(extra);
            match solve_constraints_within(&shell, prog, &cs, &LIMITS) {
                SatOutcome::Sat { model } => Ok(Some(state_values(model))),
                SatOutcome::Unsat => Ok(None),
                SatOutcome::Unknown { .. } => {
                    Err("the solver gave no answer within its limits".to_string())
                }
                SatOutcome::Error { .. } => {
                    Err("the clauses use a form the solver encoding does not cover".to_string())
                }
            }
        };
        let Some(example) = ask(vec![negate(&goal)])? else {
            return Ok(None);
        };
        // From the same start, does any outcome keep the rule?
        let start: Option<Vec<Spanned<Expr>>> = example.iter().filter_map(starts_as).collect();
        let outcome = match start {
            None => Outcome::MayViolate,
            Some(mut cs) => {
                cs.push(goal);
                match ask(cs)? {
                    Some(_) => Outcome::MayViolate,
                    None => Outcome::Violates,
                }
            }
        };
        Ok(Some((outcome, example)))
    }
}

/// `path == value` for the state before; the outer `None` when the model
/// leaves it open, the inner one when the value has no literal form.
fn starts_as(v: &StateValue) -> Option<Option<Spanned<Expr>>> {
    let value = v.pre.as_ref()?;
    let span = Span::new(0, 0);
    let literal = if let Ok(n) = value.parse() {
        Expr::IntLit(n)
    } else if let Ok(b) = value.parse() {
        Expr::BoolLit(b)
    } else if let Some(s) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        Expr::StringLit(s.to_string())
    } else if value.chars().all(|c| c == '_' || c.is_ascii_alphanumeric()) {
        Expr::Ident(value.clone())
    } else {
        return Some(None);
    };
    Some(Some(Spanned::new(
        Expr::BinOp(
            Box::new(path_to_expr(&v.path)),
            BinOp::Eq,
            Box::new(Spanned::new(literal, span.clone())),
        ),
        span,
    )))
}

impl SafetyConcern {
    /// - `S0014` (warning) a field the rule depends on is modified and not
    ///   described;
    /// - `S0015` (error under `strict`) the operation breaks the rule;
    /// - `S0016` (warning) it may, or (info) that could not be decided.
    ///
    /// None for a rule that also speaks of an object the operation does not
    /// have: common, and nothing the author of the operation can act on. It
    /// stays in the JSON summary.
    pub fn diagnostic(&self, span: &Span, strict: bool) -> Option<Diagnostic> {
        if !self.unmatched.is_empty() {
            return None;
        }
        let Self { intent, rule, .. } = self;
        let list = |fs: &[String]| format!("`{}`", fs.join("`, `"));
        let unproved = "`intent check` proves a safety rule only for operations of the same \
                        file that declare its parameters under the same names; this one is not \
                        among them";
        let (level, code, message, mut notes) = match self.outcome {
            Outcome::Undescribed => (
                DiagLevel::Warning,
                "S0014",
                format!(
                    "intent `{intent}` may change {}, which `{rule}` depends on, without saying to what",
                    list(&self.undescribed)
                ),
                vec![
                    "add an `ensure` for it (for example that it stays the same), or take it out \
                     of `modifies`"
                        .to_string(),
                ],
            ),
            Outcome::Violates => (
                if strict {
                    DiagLevel::Error
                } else {
                    DiagLevel::Warning
                },
                "S0015",
                format!("intent `{intent}` breaks `{rule}`"),
                vec![unproved.to_string()],
            ),
            Outcome::MayViolate => (
                DiagLevel::Warning,
                "S0016",
                format!("intent `{intent}` may break `{rule}`: its clauses do not rule it out"),
                vec![unproved.to_string()],
            ),
            Outcome::Undetermined => (
                DiagLevel::Info,
                "S0016",
                format!("whether intent `{intent}` keeps `{rule}` is not known"),
                Vec::new(),
            ),
        };
        if let Some(values) = &self.example {
            let shown = crate::smt::Counterexample {
                values: values.clone(),
            };
            notes.insert(0, format!("e.g. {shown}"));
        }
        notes.extend(self.reason.clone());
        Some(Diagnostic {
            level,
            code: code.to_string(),
            message,
            span: span.clone(),
            notes,
        })
    }
}
