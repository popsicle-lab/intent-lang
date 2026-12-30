//! `intent diff`: the direction of a change is decided by the solver, per
//! operation and separately for what it accepts and what it promises.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use intent_lang_core::diff::{
    diff, impact, Change, ChangeKind, ClauseEffect, DeclKind, DiffReport, Direction, ReasonCode,
    Version,
};
use intent_lang_core::program::{resolve_file, Loader};
use intent_lang_core::smt::SolverLimits;
use Direction::*;

const LIMITS: SolverLimits = SolverLimits {
    timeout_ms: 10_000,
    resources: Some(3_000_000),
};

fn version(root: &str, files: &[(&str, &str)]) -> Version {
    let mut loader = Loader::new();
    let paths: Vec<PathBuf> = files.iter().map(|(p, _)| Path::new(root).join(p)).collect();
    for (path, (_, src)) in paths.iter().zip(files) {
        loader.insert_source(path, src).expect("parse");
    }
    Version {
        root: PathBuf::from(root),
        files: paths
            .iter()
            .map(|p| {
                let f = resolve_file(&mut loader, p).unwrap();
                assert!(f.diagnostics.is_empty(), "{:?}", f.diagnostics);
                f
            })
            .collect(),
    }
}

fn diff_programs(old: &[(&str, &str)], new: &[(&str, &str)]) -> DiffReport {
    diff(&version("old", old), &version("new", new), &LIMITS)
}

fn diff_files(old: &str, new: &str) -> DiffReport {
    diff_programs(&[("a.intent", old)], &[("a.intent", new)])
}

const TYPES: &str = r#"
enum State { Draining, Active, Retired }
type Caller { orgAdmin: Bool  admin: Bool }
type Pool { state: State  runs: Int  cached: Int  revoked: Bool  cleared: Bool }
"#;

fn op(clauses: &str) -> String {
    format!("{TYPES}\nintent Op(c: Caller, p: Pool) {{\n{clauses}\n}}")
}

fn change<'a>(r: &'a DiffReport, name: &str) -> &'a Change {
    r.changes
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("{name} is not reported: {:#?}", r.changes))
}

fn directions(c: &Change) -> (Direction, Direction) {
    let cmp = c.comparison.as_ref().expect("a modified operation");
    (cmp.precondition.direction, cmp.postcondition.direction)
}

#[test]
fn directions_follow_the_meaning_of_the_clauses() {
    // (what, old, new, precondition, postcondition, potentially breaking)
    let cases = [
        (
            "one of two roles is no longer enough",
            "require role: c.orgAdmin || c.admin else reject",
            "require role: c.orgAdmin else reject",
            Tighter,
            Unchanged,
            false,
        ),
        (
            "another state is accepted",
            "require s: p.state == Active else reject\n ensure p.state' == Draining",
            "require s: p.state == Active || p.state == Draining else reject\n ensure p.state' == Draining",
            Looser,
            Unchanged,
            true,
        ),
        (
            "one condition swapped for another, one more promise",
            "require p.runs == 0 && p.revoked else reject\n ensure p.state' == Retired",
            "require p.runs == 0 else reject\n require p.cleared else reject\n ensure p.state' == Retired && p.revoked'",
            Mixed,
            Stronger,
            true,
        ),
        (
            "stricter and promising more",
            "require c.admin\n ensure p.runs' >= 0",
            "require c.admin && p.runs > 0\n ensure p.runs' >= 1",
            Tighter,
            Stronger,
            false,
        ),
        (
            "a promise dropped",
            "ensure p.state' == Retired\n ensure p.revoked'",
            "ensure p.state' == Retired",
            Unchanged,
            Weaker,
            true,
        ),
        (
            "another outcome",
            "ensure p.runs' == 0",
            "ensure p.runs' == 1",
            Unchanged,
            Mixed,
            true,
        ),
        (
            "other wording",
            "require p.runs > 0\n ensure !p.cleared ==> p.runs' >= 1",
            "require 1 <= p.runs\n ensure p.cleared || p.runs' > 0",
            Equivalent,
            Equivalent,
            false,
        ),
        (
            "a clause split in two",
            "require c.admin && p.runs == 0",
            "require c.admin\n require p.runs == 0",
            Equivalent,
            Unchanged,
            false,
        ),
        (
            "an enum value written qualified",
            "ensure p.state' == Retired",
            "ensure p.state' == State.Retired",
            Unchanged,
            Equivalent,
            false,
        ),
        (
            "an invariant written with primes",
            "ensure p.runs' == p.runs\n invariant p.runs >= 0",
            "ensure p.runs' == p.runs\n invariant p.runs' >= 0",
            Unchanged,
            Equivalent,
            false,
        ),
    ];
    for (what, old, new, pre, post, breaking) in cases {
        let r = diff_files(&op(old), &op(new));
        let c = change(&r, "Op");
        assert_eq!(directions(c), (pre, post), "{what}: {c:#?}");
        assert_eq!(c.potentially_breaking, breaking, "{what}");
        assert_eq!(
            r.summary.potentially_breaking,
            usize::from(breaking),
            "{what}"
        );
        let keeps = |d: Direction| matches!(d, Unchanged | Equivalent);
        let only_reworded = keeps(pre) && keeps(post);
        assert_eq!(
            r.summary.operations.equivalent,
            usize::from(only_reworded),
            "{what}"
        );
    }
}

#[test]
fn a_direction_comes_with_the_state_that_shows_it() {
    let r = diff_files(
        &op("require s: p.state == Active"),
        &op("require s: p.state == Active || p.state == Draining\n require idle: p.runs == 0"),
    );
    let cmp = change(&r, "Op").comparison.as_ref().unwrap();
    let value = |vs: &Option<Vec<intent_lang_core::smt::StateValue>>, path: &str| {
        let vs = vs.as_ref().unwrap();
        vs.iter()
            .find(|v| v.path == path)
            .unwrap()
            .pre
            .clone()
            .unwrap()
    };
    assert_eq!(cmp.precondition.direction, Mixed);
    assert_eq!(value(&cmp.precondition.admitted, "p.state"), "Draining");
    assert_eq!(value(&cmp.precondition.excluded, "p.state"), "Active");
    assert_ne!(value(&cmp.precondition.excluded, "p.runs"), "0");

    // Each clause on its own: the removed one is implied by nothing now.
    let effects: Vec<(ChangeKind, &str, ClauseEffect)> = cmp
        .clauses
        .iter()
        .map(|c| (c.change, c.id.as_str(), c.effect))
        .collect();
    assert_eq!(
        effects,
        vec![
            (ChangeKind::Removed, "Op/s", ClauseEffect::ChangesBehavior),
            (ChangeKind::Added, "Op/s", ClauseEffect::Implied),
            (ChangeKind::Added, "Op/idle", ClauseEffect::ChangesBehavior),
        ]
    );
}

#[test]
fn what_cannot_be_compared_is_undetermined_with_the_reason() {
    let renamed = |from: &str, to: &str, clauses: &str| op(clauses).replace(from, to);
    let cases = [
        (
            "a field is gone; what it promises can still be compared",
            op("require p.cached == 0\n ensure p.revoked'"),
            renamed(
                "cached: Int",
                "stored: Int",
                "require p.stored == 0\n ensure p.revoked' && p.cleared'",
            ),
            (Undetermined, Stronger),
            ReasonCode::FieldsChanged,
        ),
        (
            "a field has another type",
            op("require p.revoked"),
            renamed("revoked: Bool", "revoked: Int", "require p.revoked > 0"),
            (Undetermined, Unchanged),
            ReasonCode::TypeChanged,
        ),
        (
            "an enum value is replaced by one of another name",
            op("require p.state == Draining"),
            renamed("Draining", "Closing", "require p.state == Closing"),
            (Undetermined, Unchanged),
            ReasonCode::EnumValuesChanged,
        ),
        (
            "no state satisfies both preconditions",
            op("require p.runs == 0\n ensure p.revoked'"),
            op("require p.runs == 1\n ensure !p.revoked'"),
            (Mixed, Undetermined),
            ReasonCode::NoCommonState,
        ),
        (
            "a function call",
            format!(
                "function ok(n: Int) -> Bool {{ n > 0 }}\n{}",
                op("require ok(p.runs)")
            ),
            format!(
                "function ok(n: Int) -> Bool {{ n > 0 }}\n{}",
                op("require ok(p.cached)")
            ),
            (Undetermined, Unchanged),
            ReasonCode::Unsupported,
        ),
    ];
    for (what, old, new, expected, code) in cases {
        let r = diff_files(&old, &new);
        let c = change(&r, "Op");
        assert_eq!(directions(c), expected, "{what}: {c:#?}");
        let cmp = c.comparison.as_ref().unwrap();
        let reasons = [&cmp.precondition.reason, &cmp.postcondition.reason];
        let codes: Vec<ReasonCode> = reasons.into_iter().flatten().map(|r| r.code).collect();
        assert_eq!(codes, vec![code], "{what}");
        assert!(c.potentially_breaking, "{what}");
        assert_eq!(r.summary.operations.undetermined, 1, "{what}");
        assert_eq!(
            r.summary.operations.undetermined_reasons[&code], 1,
            "{what}"
        );
    }
}

/// `Rejected` → `OpRejected` in place is taken for a rename and said so.
#[test]
fn an_enum_value_that_only_got_a_longer_name_is_followed() {
    let old = r#"
enum S { Rejected, Queued }
type R { state: S  accepted: Bool }
intent Queue(r: R) { ensure r.state' == Queued }
intent Reject(r: R) { ensure r.state' == Rejected  ensure r.accepted' == false }
"#;
    let new = r#"
enum S { OpRejected, OpQueued }
type R { state: S  accepted: Bool }
intent Queue(r: R) { ensure r.state' == OpQueued }
intent Reject(r: R) { ensure r.state' == OpRejected }
"#;
    let r = diff_files(old, new);
    assert_eq!(directions(change(&r, "Queue")), (Unchanged, Equivalent));
    assert_eq!(directions(change(&r, "Reject")), (Unchanged, Weaker));
    let renames: Vec<(&str, &str)> = r
        .assumed_renames
        .iter()
        .map(|v| (v.from.as_str(), v.to.as_str()))
        .collect();
    assert_eq!(
        renames,
        vec![("Rejected", "OpRejected"), ("Queued", "OpQueued")]
    );
}

#[test]
fn a_renamed_parameter_changes_nothing() {
    let old =
        "type B { n: Int }\nintent Op(b: B) { modifies b.n  require b.n > 0  ensure b.n' == 0 }";
    let new = "type B { n: Int }\nintent Op(backup: B) { modifies backup.n  require backup.n > 0  ensure backup.n' == 0 }";
    let c = change(&diff_files(old, new), "Op").clone();
    assert_eq!(directions(&c), (Equivalent, Equivalent));
    assert!(c.comparison.unwrap().frame.added.is_empty());
}

#[test]
fn weaker_than_a_contradiction_is_explained() {
    let r = diff_files(
        &op("ensure p.revoked'\n ensure p.revoked' == false"),
        &op("ensure p.revoked' == false"),
    );
    let c = change(&r, "Op");
    assert_eq!(directions(c), (Unchanged, Weaker));
    let reason = c.comparison.as_ref().unwrap().postcondition.reason.as_ref();
    assert_eq!(reason.unwrap().code, ReasonCode::OldContradictory);
    assert_eq!(r.summary.operations.undetermined, 0);
}

#[test]
fn rejection_and_frame_changes_are_reported_on_their_own() {
    let old = op("modifies p.runs\n require a: c.admin\n require b: p.runs > 0 else reject\n ensure p.runs' == 0");
    let new = op("modifies p.runs, p.cached\n require a: c.admin else reject\n require b: p.runs > 0\n ensure p.runs' == 0");
    let r = diff_files(&old, &new);
    let c = change(&r, "Op");
    let cmp = c.comparison.as_ref().unwrap();
    assert_eq!(directions(c), (Unchanged, Unchanged));
    assert_eq!(cmp.reject.added, vec!["Op/a"]);
    assert_eq!(cmp.reject.removed, vec!["Op/b"]);
    assert_eq!(cmp.frame.added, vec!["p.cached"]);
    assert_eq!(cmp.frame.unconstrained, vec!["p.cached"]);
    assert!(c.potentially_breaking);
    assert_eq!(r.summary.operations.equivalent, 0);

    // Tightened wording under the same label still pairs up.
    let r = diff_files(
        &op("require b: p.runs > 0 else reject"),
        &op("require b: p.runs > 1"),
    );
    let cmp = change(&r, "Op").comparison.as_ref().unwrap();
    assert_eq!(cmp.reject.removed, vec!["Op/b"]);
}

#[test]
fn a_directory_is_one_program() {
    let shared = "enum State { On, Off }\ntype Lamp { state: State }";
    let goal =
        |ops: &str| format!("@capability(\"开关\") goal \"能开关灯\" {{ realized_by: [{ops}] }}");
    let on = "import \"./shared.intent\"\nintent TurnOn(l: Lamp) { ensure l.state' == On }";
    let off = "import \"./shared.intent\"\nintent TurnOff(l: Lamp) { ensure l.state' == Off }";
    let both = "import \"./shared.intent\"\n\
                intent TurnOn(l: Lamp) { ensure l.state' == On }\n\
                intent TurnOff(l: Lamp) { require l.state == On  ensure l.state' == Off }";
    let r = diff_programs(
        &[
            ("goals.intent", &goal("TurnOn")),
            ("off.intent", off),
            ("on.intent", on),
            ("shared.intent", shared),
        ],
        &[
            ("goals.intent", &goal("TurnOn, TurnOff")),
            ("lamp.intent", both),
            (
                "shared.intent",
                &shared.replace("On, Off", "On, Off, Broken"),
            ),
        ],
    );
    // The enum two files import changed once; an operation in another file
    // is the same operation.
    let changed: Vec<(DeclKind, &str)> = r
        .changes
        .iter()
        .map(|c| (c.decl_kind, c.name.as_str()))
        .collect();
    assert_eq!(
        changed,
        vec![
            (DeclKind::Intent, "TurnOff"),
            (DeclKind::Goal, "能开关灯"),
            (DeclKind::Enum, "State"),
        ]
    );
    assert_eq!((r.summary.added, r.summary.removed), (0, 0));
    assert_eq!(r.moved.len(), 1);
    assert_eq!(
        (
            r.moved[0].name.as_str(),
            r.moved[0].from.as_str(),
            r.moved[0].to.as_str()
        ),
        ("TurnOn", "on.intent", "lamp.intent")
    );

    let goal = change(&r, "能开关灯");
    assert_eq!(goal.details, vec!["+ realized_by: TurnOff"]);
    assert!(!goal.potentially_breaking);
    let g = &r.goals[0];
    assert_eq!(
        (
            g.kind.as_deref(),
            g.group.as_deref(),
            g.operations.as_slice()
        ),
        (
            Some("capability"),
            Some("开关"),
            &["TurnOff".to_string()][..]
        )
    );
    assert_eq!(
        change(&r, "TurnOff").goals.as_deref(),
        Some(&["能开关灯".to_string()][..])
    );
}

/// A goal's name is prose; `@id` is what stays when it is reworded.
#[test]
fn a_goal_with_an_id_survives_a_new_name() {
    let goal = |ann: &str, name: &str| {
        op("require c.admin") + &format!("\n{ann} goal \"{name}\" {{ realized_by: [Op] }}")
    };
    let id = "@id(\"resize\")";
    let r = diff_files(&goal(id, "old words"), &goal(id, "new words"));
    let c = change(&r, "new words");
    assert_eq!(c.kind, ChangeKind::Modified);
    assert_eq!(c.details, vec!["- name: old words", "+ name: new words"]);
    assert_eq!(r.goals.len(), 1);
    assert_eq!(r.goals[0].id.as_deref(), Some("resize"));

    let r = diff_files(&goal("", "old words"), &goal("", "new words"));
    assert_eq!((r.summary.added, r.summary.removed), (1, 1));
}

#[test]
fn two_types_of_one_name_stay_apart() {
    let old = [
        (
            "a.intent",
            "enum S { A, B }\ntype T { s: S }\nintent X(t: T) { require t.s == A }",
        ),
        (
            "b.intent",
            "enum S { B, C }\ntype T { s: S }\nintent Y(t: T) { require t.s == C }",
        ),
    ];
    let new = [
        (
            "a.intent",
            "enum S { A, B }\ntype T { s: S }\nintent X(t: T) { require t.s != B }",
        ),
        (
            "b.intent",
            "enum S { B, C }\ntype T { s: S }\nintent Y(t: T) { require t.s != C }",
        ),
    ];
    let r = diff_programs(&old, &new);
    assert_eq!(directions(change(&r, "X")).0, Equivalent);
    assert_eq!(directions(change(&r, "Y")).0, Mixed);
    assert_eq!(r.changes.len(), 2, "{:#?}", r.changes);
}

#[test]
fn only_operations_that_changed_meaning_affect_goals() {
    let file = |a: &str, b: &str| {
        format!(
            "{TYPES}\ngoal \"g1\" {{ realized_by: [A] }}\ngoal \"g2\" {{ realized_by: [B] }}\n\
             intent A(p: Pool) {{ require {a} }}\nintent B(p: Pool) {{ require {b} }}"
        )
    };
    let (old, new) = (
        file("p.runs > 0", "p.runs > 0"),
        file("p.runs >= 1", "p.runs > 1"),
    );
    let r = impact(
        &version("old", &[("a.intent", &old)]),
        &version("new", &[("a.intent", &new)]),
        &LIMITS,
    );
    assert_eq!(r.affected_goals, vec!["g2"]);
}

/// A question the solver cannot settle ends at its limit, as undetermined,
/// and the same way every time.
#[test]
fn a_hard_question_ends_undetermined_and_reproducibly() {
    let hard = |n: i64| {
        format!(
            "type N {{ x: Int  y: Int  z: Int }}\nintent Op(n: N) {{\n\
             require n.x * n.x * n.x + n.y * n.y * n.y + n.z * n.z * n.z == {n}\n}}"
        )
    };
    let limits = SolverLimits {
        timeout_ms: 5_000,
        resources: Some(200_000),
    };
    let run = || {
        let (old, new) = (hard(114), hard(390));
        diff(
            &version("old", &[("a.intent", &old)]),
            &version("new", &[("a.intent", &new)]),
            &limits,
        )
    };
    let start = Instant::now();
    let r = run();
    assert!(start.elapsed() < Duration::from_secs(20));
    let c = change(&r, "Op");
    assert_eq!(directions(c).0, Undetermined);
    let cmp = c.comparison.as_ref().unwrap();
    assert_eq!(
        cmp.precondition.reason.as_ref().unwrap().code,
        ReasonCode::SolverLimit
    );
    let json = |r: &DiffReport| serde_json::to_string(r).unwrap();
    assert_eq!(json(&r), json(&run()));
}
