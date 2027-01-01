//! A conditional clause (`A ==> B`) is only checked where `A` holds: the
//! generator makes every way it can hold happen, and a clause whose
//! condition never held is not reported as passed.

use std::path::Path;

use intent_lang_accept::binding::Binding;
use intent_lang_accept::codegen::{generate, Gap, GenOutput, GenRequest};
use intent_lang_accept::coverage::{CoverageFormat, CoverageResult, ExternalCoverage};
use intent_lang_accept::report::{
    build_report, AcceptanceReport, BindingRun, BranchStatus, ClauseResult, ClauseStatus, Expect,
    GateMode, Observed, Origin, Outcome, Stage, TestResult, Verdict, Violation,
};

const BINDING: &str = r#"
[meta]
intent_file = "backup.intent"
adapter = "python-pytest"
target = "demo"
name = "python"
[types.Backup]
construct = "demo.Backup({expired}, {pinned}, {size}, {deleted})"
[state."Backup.expired"]
read = "{self}.expired"
[state."Backup.pinned"]
read = "{self}.pinned"
[state."Backup.size"]
read = "{self}.size"
[state."Backup.deleted"]
read = "{self}.deleted"
[ops.Reclaim]
call = "demo.reclaim({b})"
"#;

fn generated(clauses: &str) -> GenOutput {
    let src = format!(
        "type Backup {{ expired: Bool  pinned: Bool  size: Int  deleted: Bool }}\n\
         intent Reclaim(b: Backup) {{\n  modifies b.deleted\n{clauses}\n}}"
    );
    let prog = intent_lang_syntax::parse(&src).unwrap();
    let binding: Binding = toml::from_str(BINDING).unwrap();
    generate(&GenRequest {
        prog: &prog,
        binding: &binding,
        intent_file: Path::new("Cargo.toml"),
        binding_file: Path::new("Cargo.toml"),
        out_dir: Path::new("intent-accept"),
    })
    .unwrap()
}

/// The report when every generated test passes except those `fails` names a
/// violated clause for.
fn report(
    gen: &GenOutput,
    external: &[ExternalCoverage],
    gate: GateMode,
    fails: &dyn Fn(&str) -> Option<String>,
) -> AcceptanceReport {
    let results: Vec<TestResult> = gen
        .manifest
        .tests
        .iter()
        .map(|t| TestResult {
            name: t.name.clone(),
            failure: fails(&t.name),
            stage: Some(Stage::Check),
            violated: fails(&t.name).map(|clause_id| Violation {
                clause_id,
                message: "x".to_string(),
            }),
            ..TestResult::default()
        })
        .collect();
    let runs = [BindingRun {
        manifest: &gen.manifest,
        results: &results,
    }];
    build_report("backup.intent", &runs, external, gate, Expect::Pass)
}

fn all_passed(gen: &GenOutput, gate: GateMode) -> AcceptanceReport {
    report(gen, &[], gate, &|_| None)
}

fn clause<'a>(r: &'a AcceptanceReport, id: &str) -> &'a ClauseResult {
    r.clauses
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("{id} missing: {:?}", r.clauses))
}

fn branch_statuses(c: &ClauseResult) -> Vec<BranchStatus> {
    c.condition
        .as_ref()
        .unwrap()
        .branches
        .iter()
        .map(|b| b.status)
        .collect()
}

#[test]
fn every_way_a_condition_holds_gets_a_scenario_where_nothing_else_explains_the_outcome() {
    let gen = generated(
        "  require fresh: b.deleted == false\n\
         \x20 ensure due: (b.expired && b.pinned == false) ==> b.deleted'\n\
         \x20 ensure kept: (b.expired == false || b.pinned) ==> b.deleted' == false",
    );
    let r = all_passed(&gen, GateMode::Strict);
    let kept = clause(&r, "Reclaim/kept");
    assert_eq!(
        branch_statuses(kept),
        vec![BranchStatus::Exercised, BranchStatus::Exercised]
    );
    // Pinned while expired: an implementation that only looks at `expired`
    // is wrong here and nowhere else.
    assert!(
        gen.test_code.contains("demo.Backup(True, True, 0, False)"),
        "{}",
        gen.test_code
    );
    assert_eq!(r.summary.conditions.clauses, 2);
    assert_eq!(r.summary.conditions.branches_exercised, 3);
    assert_eq!(r.gate.verdict, Verdict::Pass);

    // `exercised` counts scenarios where the condition held, not all of them.
    let due = clause(&r, "Reclaim/due");
    assert!(due.exercised.unwrap() < due.scenarios, "{due:?}");
    // A clause without a condition is exercised by every scenario.
    let frame = clause(&r, "Reclaim/frame");
    assert_eq!(frame.exercised, Some(frame.scenarios));
    assert!(frame.condition.is_none());
}

#[test]
fn a_condition_the_requires_exclude_is_unexercised_and_says_so() {
    let gen = generated(
        "  require small: b.size < 10\n\
         \x20 ensure done: b.deleted' == true\n\
         \x20 ensure huge: b.size > 100 ==> b.deleted' == true",
    );
    let strict = all_passed(&gen, GateMode::Strict);
    let huge = clause(&strict, "Reclaim/huge");
    assert_eq!(huge.status, ClauseStatus::Unexercised);
    assert_eq!(huge.exercised, Some(0));
    assert!(huge.scenarios > 0);
    assert!(
        huge.reason.as_deref().unwrap().contains("can never hold"),
        "{huge:?}"
    );
    assert_eq!(branch_statuses(huge), vec![BranchStatus::Unreachable]);
    assert_eq!(strict.summary.unexercised, 1);
    assert_eq!(strict.summary.conditions.branches_unreachable, 1);
    assert_eq!(strict.gate.verdict, Verdict::Fail);
    assert_eq!(
        all_passed(&gen, GateMode::Lenient).gate.verdict,
        Verdict::PassWithPending
    );
}

#[test]
fn a_condition_under_which_the_clauses_disagree_is_contradictory() {
    let gen = generated(
        "  ensure due: b.expired ==> b.deleted' == true\n\
         \x20 ensure kept: b.pinned ==> b.deleted' == false\n\
         \x20 ensure both: (b.expired && b.pinned) ==> b.deleted' == false",
    );
    let r = all_passed(&gen, GateMode::Strict);
    let both = clause(&r, "Reclaim/both");
    assert_eq!(both.status, ClauseStatus::Unexercised);
    assert_eq!(branch_statuses(both), vec![BranchStatus::Contradictory]);
    assert_eq!(clause(&r, "Reclaim/due").status, ClauseStatus::Passed);
}

/// Whether `b.deleted'` held is only known once the operation ran: the test
/// records it, and without a record the report says it does not know.
#[test]
fn a_condition_on_the_state_afterwards_is_judged_by_what_the_run_recorded() {
    let gen = generated(
        "  ensure small: b.deleted' == true ==> b.size < 100\n\
         \x20 require ok: b.size < 100",
    );
    assert!(
        gen.test_code.contains("intent_record(\"held\""),
        "{}",
        gen.test_code
    );
    let with = |held: Option<bool>| {
        let results: Vec<TestResult> = gen
            .manifest
            .tests
            .iter()
            .map(|t| TestResult {
                name: t.name.clone(),
                observed: held
                    .map(|held| Observed {
                        clause_id: "Reclaim/small".to_string(),
                        branch: 0,
                        held,
                    })
                    .into_iter()
                    .collect(),
                ..TestResult::default()
            })
            .collect();
        let runs = [BindingRun {
            manifest: &gen.manifest,
            results: &results,
        }];
        let r = build_report("b.intent", &runs, &[], GateMode::Strict, Expect::Pass);
        let c = clause(&r, "Reclaim/small");
        (
            c.status,
            c.gap,
            c.exercised,
            branch_statuses(c)[0],
            r.gate.verdict,
        )
    };
    let tests = gen.manifest.tests.len();
    assert_eq!(
        with(Some(true)),
        (
            ClauseStatus::Passed,
            None,
            Some(tests),
            BranchStatus::Exercised,
            Verdict::Pass
        )
    );
    assert_eq!(
        with(Some(false)),
        (
            ClauseStatus::Unexercised,
            Some(Gap::ConditionUnexercised),
            Some(0),
            BranchStatus::Unexercised,
            Verdict::Fail
        )
    );
    assert_eq!(
        with(None),
        (
            ClauseStatus::Passed,
            Some(Gap::ConditionUnknown),
            None,
            BranchStatus::Undetermined,
            Verdict::Pass
        )
    );
}

/// The gap says what is missing, whatever the wording of the reason.
#[test]
fn every_clause_without_a_verdict_has_a_gap() {
    let gen = generated(
        "  require small: b.size < 10\n\
         \x20 ensure done: b.deleted' == true\n\
         \x20 ensure huge: b.size > 100 ==> b.deleted' == true\n\
         \x20 ensure all: forall n: Int, n + 1 > n",
    );
    // A quantified ensure keeps the solver from finding scenarios.
    let r = all_passed(&gen, GateMode::Strict);
    let gap = |id: &str| clause(&r, id).gap;
    assert_eq!(gap("Reclaim/all"), Some(Gap::Quantified));
    assert_eq!(gap("Reclaim/done"), Some(Gap::NoScenario));
    assert_eq!(r.summary.intents_without_example, vec!["Reclaim"]);
    let open: usize = r.summary.gaps.values().sum();
    assert_eq!(open, r.clauses.len());

    let gen = generated("  ensure done: b.deleted' == true");
    let r = report(&gen, &[], GateMode::Strict, &|_| {
        Some("Reclaim/done".to_string())
    });
    assert_eq!(clause(&r, "Reclaim/done").gap, Some(Gap::Violated));
    let runs = [BindingRun {
        manifest: &gen.manifest,
        results: &[],
    }];
    let r = build_report("b.intent", &runs, &[], GateMode::Strict, Expect::Pass);
    assert_eq!(clause(&r, "Reclaim/done").gap, Some(Gap::NotRun));
}

/// Two enums share `Unspecified`; the binding is asked for the name the
/// requirements declare, not the internal one.
#[test]
fn shared_variant_names_reach_the_binding_as_declared() {
    use intent_lang_core::program::{resolve_file, Loader};
    let src = "enum Phase { Unspecified, Running }\nenum Layout { Unspecified, Flat }\n\
               type Job { phase: Phase  layout: Layout }\n\
               intent Start(j: Job) {\n\
               \x20 require j.phase == Unspecified && j.layout == Layout.Unspecified\n\
               \x20 ensure j.phase' == Running && j.layout' == Unspecified\n}";
    let mut loader = Loader::new();
    loader.insert_source(Path::new("j.intent"), src).unwrap();
    let prog = resolve_file(&mut loader, Path::new("j.intent"))
        .unwrap()
        .program;
    let binding: Binding = toml::from_str(
        r#"
        [meta]
        intent_file = "j.intent"
        adapter = "python-pytest"
        target = "demo"
        [types.Job]
        construct = "demo.Job({phase}, {layout})"
        [enums.Phase]
        variant = "demo.Phase.{variant}"
        [enums.Layout]
        variant = "demo.Layout.{variant}"
        [state."Job.phase"]
        read = "{self}.phase"
        [state."Job.layout"]
        read = "{self}.layout"
        [ops.Start]
        call = "demo.start({j})"
        "#,
    )
    .unwrap();
    let gen = generate(&GenRequest {
        prog: &prog,
        binding: &binding,
        intent_file: Path::new("Cargo.toml"),
        binding_file: Path::new("Cargo.toml"),
        out_dir: Path::new("intent-accept"),
    })
    .unwrap();
    let code = &gen.test_code;
    assert!(
        code.contains("demo.Job(demo.Phase.Unspecified, demo.Layout.Unspecified)"),
        "{code}"
    );
    assert!(
        code.contains(r#"post["j.layout"] == demo.Layout.Unspecified"#),
        "{code}"
    );
}

/// A solver that gave up has not shown that the condition is impossible.
#[test]
fn an_unsolved_condition_is_reported_as_not_known() {
    use intent_lang_accept::codegen::BranchReach;
    let mut gen = generated(
        "  require small: b.size < 10\n\
         \x20 ensure done: b.deleted' == true\n\
         \x20 ensure huge: b.size > 100 ==> b.deleted' == true",
    );
    let branch = &mut gen.manifest.conditions[0].branches[0];
    branch.reach = BranchReach::Unknown;
    branch.reason = Some("Z3 returned unknown".to_string());
    let r = all_passed(&gen, GateMode::Strict);
    let huge = clause(&r, "Reclaim/huge");
    assert_eq!(huge.status, ClauseStatus::Unexercised);
    let reason = huge.reason.as_deref().unwrap();
    assert!(
        reason.contains("not known: Z3 returned unknown"),
        "{reason}"
    );
    assert_eq!(r.gate.verdict, Verdict::Fail);
}

#[test]
fn hand_written_tests_can_cover_an_unexercised_clause() {
    let gen = generated(
        "  require small: b.size < 10\n\
         \x20 ensure done: b.deleted' == true\n\
         \x20 ensure huge: b.size > 100 ==> b.deleted' == true",
    );
    let e2e = ExternalCoverage {
        source: "e2e".to_string(),
        file: "e2e.json".to_string(),
        format: CoverageFormat::Json,
        results: vec![CoverageResult {
            clause: "Reclaim/huge".to_string(),
            test: "test_huge".to_string(),
            outcome: Outcome::Passed,
            origin: Origin::Unknown,
            stage: None,
            blocked: false,
        }],
        untagged: 0,
    };
    let r = report(&gen, &[e2e], GateMode::Strict, &|_| None);
    let huge = clause(&r, "Reclaim/huge");
    assert_eq!(huge.status, ClauseStatus::Passed);
    assert_eq!(huge.exercised, Some(1));
    assert_eq!(huge.sources[0].status, ClauseStatus::Unexercised);
}

/// The scenario made for `kept` stopped at an earlier assertion, so `kept`
/// was only evaluated where its condition does not hold.
#[test]
fn a_clause_whose_exercising_scenarios_failed_earlier_is_blocked() {
    let gen = generated(
        "  ensure sized: b.size >= 0 || b.size < 0\n\
         \x20 ensure gone: b.expired ==> b.deleted' == true\n\
         \x20 ensure kept: b.pinned ==> b.deleted' == false",
    );
    let exercising = &gen.manifest.conditions[1].branches[0].tests;
    assert!(!exercising.is_empty() && exercising.len() < gen.manifest.tests.len());
    let r = report(&gen, &[], GateMode::Strict, &|test| {
        exercising
            .iter()
            .any(|t| t == test)
            .then(|| "Reclaim/sized".to_string())
    });
    assert_eq!(clause(&r, "Reclaim/sized").status, ClauseStatus::Failed);
    let kept = clause(&r, "Reclaim/kept");
    assert_eq!(kept.status, ClauseStatus::Blocked, "{kept:?}");
    assert_eq!(kept.exercised, Some(0));
}

/// An invariant written without primes is about every state. Checked as
/// written it only read the input the test itself had chosen.
#[test]
fn an_unprimed_invariant_is_checked_after_the_operation() {
    let gen = generated(
        "  ensure done: b.deleted' == true\n\
         \x20 invariant sized: b.deleted ==> b.size >= 0",
    );
    let line = gen
        .test_code
        .lines()
        .find(|l| l.contains("\"Reclaim/sized\"") && l.contains("assert"))
        .unwrap();
    assert!(line.contains(r#"post["b.deleted"]"#), "{line}");
    assert!(!line.contains("pre["), "{line}");
}

#[test]
fn generation_is_deterministic() {
    let clauses = "  require fresh: b.deleted == false\n\
         \x20 ensure kept: (b.expired == false || b.pinned || b.size > 7) ==> b.deleted' == false";
    let (a, b) = (generated(clauses), generated(clauses));
    assert_eq!(a.test_code, b.test_code);
}
