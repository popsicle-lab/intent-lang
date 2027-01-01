//! R13 and R5 item 4: one report per intent file, merged by clause over
//! several bindings and external coverage.

use std::path::Path;

use intent_lang_accept::binding::load_binding;
use intent_lang_accept::codegen::{generate, Gap, GenRequest, Manifest, ManualItem};
use intent_lang_accept::coverage::{check_coverage, load_coverage, CoverageFormat};
use intent_lang_accept::report::{
    build_report, AcceptanceReport, BindingRun, ClauseResult, ClauseStatus, Expect, GateMode,
    Origin, Stage, TestResult, Verdict, Violation,
};

const DEMO: &str = "../../examples/acceptance";

fn prog() -> intent_lang_syntax::ast::Program {
    let src = std::fs::read_to_string(Path::new(DEMO).join("transfer.intent")).unwrap();
    intent_lang_syntax::parse(&src).unwrap()
}

fn python_manifest() -> Manifest {
    let binding_file = Path::new(DEMO).join("transfer.intent.bind.toml");
    let binding = load_binding(&binding_file).unwrap();
    generate(&GenRequest {
        prog: &prog(),
        binding: &binding,
        intent_file: &Path::new(DEMO).join("transfer.intent"),
        binding_file: &binding_file,
        out_dir: Path::new("intent-accept"),
    })
    .unwrap()
    .manifest
}

fn all_pass(m: &Manifest) -> Vec<TestResult> {
    m.tests
        .iter()
        .map(|t| TestResult {
            name: t.name.clone(),
            ..TestResult::default()
        })
        .collect()
}

/// A second binding that could not observe anything: every clause manual.
fn blackbox_all_manual(python: &Manifest) -> Manifest {
    let mut m = python.clone();
    m.binding_name = "blackbox".to_string();
    m.tests.clear();
    m.manual_items = python
        .machine_clause_ids
        .iter()
        .map(|id| ManualItem {
            clause_id: id.clone(),
            gap: Gap::NotObservable,
            reason: "no observation through the public API".to_string(),
        })
        .collect();
    m.machine_clause_ids.clear();
    m
}

fn status_and_sources(
    report: &intent_lang_accept::report::AcceptanceReport,
    id: &str,
) -> (ClauseStatus, Vec<(String, ClauseStatus)>) {
    let c = report.clauses.iter().find(|c| c.id == id).unwrap();
    (
        c.status,
        c.sources
            .iter()
            .map(|s| (s.source.clone(), s.status))
            .collect(),
    )
}

#[test]
fn a_clause_manual_in_one_binding_is_covered_by_another() {
    let python = python_manifest();
    let blackbox = blackbox_all_manual(&python);
    let (py_results, bb_results) = (all_pass(&python), Vec::new());
    let runs = [
        BindingRun {
            manifest: &python,
            results: &py_results,
        },
        BindingRun {
            manifest: &blackbox,
            results: &bb_results,
        },
    ];
    let report = build_report(
        "transfer.intent",
        &runs,
        &[],
        GateMode::Strict,
        Expect::Pass,
    );
    assert_eq!(
        status_and_sources(&report, "TransferSafe/debit"),
        (
            ClauseStatus::Passed,
            vec![
                ("python".to_string(), ClauseStatus::Passed),
                ("blackbox".to_string(), ClauseStatus::ManualPending),
            ]
        )
    );
    assert_eq!(report.summary.manual_pending, 0);
    assert_eq!(report.summary.passed, 9);
    assert_eq!(report.gate.verdict, Verdict::Pass);
}

#[test]
fn a_failure_in_any_binding_fails_the_clause() {
    let python = python_manifest();
    let mut go = python.clone();
    go.binding_name = "go".to_string();
    let py_results = all_pass(&python);
    let go_results: Vec<TestResult> = go
        .tests
        .iter()
        .map(|t| TestResult {
            name: t.name.clone(),
            failure: (t.scenario == "happy").then(|| "test failed".to_string()),
            violated: (t.scenario == "happy").then(|| Violation {
                clause_id: "TransferSafe/debit".to_string(),
                message: "(sender.balance' == ...)".to_string(),
            }),
            ..TestResult::default()
        })
        .collect();
    let runs = [
        BindingRun {
            manifest: &python,
            results: &py_results,
        },
        BindingRun {
            manifest: &go,
            results: &go_results,
        },
    ];
    let report = build_report(
        "transfer.intent",
        &runs,
        &[],
        GateMode::Strict,
        Expect::Pass,
    );
    let debit = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/debit")
        .unwrap();
    assert_eq!(debit.status, ClauseStatus::Failed);
    assert_eq!(
        debit.detail.as_deref(),
        Some("clause TransferSafe/debit violated: (sender.balance' == ...)")
    );
    assert_eq!(debit.scenario.as_deref(), Some("happy"));
    assert_eq!(report.gate.verdict, Verdict::Fail);
}

fn write(dir: &Path, name: &str, text: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

#[test]
fn external_coverage_merges_by_clause_tag() {
    let scratch = tempfile::tempdir().unwrap();
    let junit = write(
        scratch.path(),
        "e2e.xml",
        r#"<testsuites><testsuite name="e2e">
<testcase classname="e2e" name="test_transfer_end_to_end"><properties><property name="intent" value="TransferSafe/debit"/><property name="intent" value="TransferSafe/credit"/></properties></testcase>
<testcase classname="e2e" name="test_untagged"/>
<testcase classname="e2e" name="test_rejects_overdraft"><properties><property name="intent" value="TransferSafe/funds"/><property name="intent.violated" value="TransferSafe/funds"/></properties><failure message="clause TransferSafe/funds: accepted an overdraft">trace</failure></testcase>
</testsuite></testsuites>"#,
    );
    let json = write(
        scratch.path(),
        "sim.json",
        r#"{"kind": "intent.external_coverage", "source": "sim", "results": [
            {"clause": "TransferSafe/positive", "test": "sim_seed_7", "status": "skipped"}
        ]}"#,
    );
    let e2e = load_coverage(&junit).unwrap();
    let sim = load_coverage(&json).unwrap();
    assert_eq!(
        (e2e.source.as_str(), e2e.format, e2e.untagged),
        ("e2e.xml", CoverageFormat::Junit, 1)
    );
    assert_eq!(e2e.results.len(), 3);
    assert_eq!(
        (sim.source.as_str(), sim.format),
        ("sim", CoverageFormat::Json)
    );

    // External coverage alone: only the tagged clauses appear.
    let report = build_report(
        "transfer.intent",
        &[],
        &[e2e.clone(), sim.clone()],
        GateMode::Lenient,
        Expect::Pass,
    );
    let statuses: Vec<(&str, ClauseStatus)> = report
        .clauses
        .iter()
        .map(|c| (c.id.as_str(), c.status))
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("TransferSafe/credit", ClauseStatus::Passed),
            ("TransferSafe/debit", ClauseStatus::Passed),
            ("TransferSafe/funds", ClauseStatus::Failed),
            ("TransferSafe/positive", ClauseStatus::Skipped),
        ]
    );
    let funds = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/funds")
        .unwrap();
    assert_eq!(funds.scenario.as_deref(), Some("test_rejects_overdraft"));

    // With the generated tests: the skipped-only clause is covered by them.
    let python = python_manifest();
    let results = all_pass(&python);
    let runs = [BindingRun {
        manifest: &python,
        results: &results,
    }];
    let report = build_report(
        "transfer.intent",
        &runs,
        &[e2e, sim],
        GateMode::Strict,
        Expect::Pass,
    );
    assert_eq!(
        status_and_sources(&report, "TransferSafe/positive"),
        (
            ClauseStatus::Passed,
            vec![
                ("python".to_string(), ClauseStatus::Passed),
                ("sim".to_string(), ClauseStatus::Skipped),
            ]
        )
    );
    assert_eq!(
        status_and_sources(&report, "TransferSafe/funds").0,
        ClauseStatus::Failed
    );
    assert_eq!(report.gate.verdict, Verdict::Fail);
}

#[test]
fn skipped_only_coverage_fails_strict_and_is_pending_in_lenient() {
    let scratch = tempfile::tempdir().unwrap();
    let json = write(
        scratch.path(),
        "t2.json",
        r#"{"kind": "intent.external_coverage", "results": [
            {"clause": "TransferSafe/debit", "test": "test_a", "status": "skipped"}
        ]}"#,
    );
    let cov = load_coverage(&json).unwrap();
    let verdict = |mode| {
        build_report("f", &[], std::slice::from_ref(&cov), mode, Expect::Pass)
            .gate
            .verdict
    };
    assert_eq!(verdict(GateMode::Strict), Verdict::Fail);
    assert_eq!(verdict(GateMode::Lenient), Verdict::PassWithPending);
}

#[test]
fn tags_naming_no_clause_are_dangling() {
    let scratch = tempfile::tempdir().unwrap();
    let json = write(
        scratch.path(),
        "t2.json",
        r#"{"kind": "intent.external_coverage", "source": "t2", "results": [
            {"clause": "TransferSafe/debit", "test": "test_a", "status": "passed"},
            {"clause": "TransferSafe/frame", "test": "test_b", "status": "passed"},
            {"clause": "TransferSafe/example[1]", "test": "test_c", "status": "passed"},
            {"clause": "TransferSafe/example[2]", "test": "test_d", "status": "passed"},
            {"clause": "TransferSafe/refund", "test": "test_e", "status": "passed"},
            {"clause": "TransferSafe/refund", "test": "test_f", "status": "failed"}
        ]}"#,
    );
    let findings: Vec<(&str, String, String)> =
        check_coverage(&prog(), &load_coverage(&json).unwrap())
            .into_iter()
            .map(|f| (f.code, f.entry, f.message))
            .collect();
    assert_eq!(
        findings,
        vec![
            (
                "B0008",
                "coverage.\"t2\"".to_string(),
                "`TransferSafe/example[2]` names no clause in the requirements (tagged on test_d)".to_string()
            ),
            (
                "B0008",
                "coverage.\"t2\"".to_string(),
                "`TransferSafe/refund` names no clause in the requirements (tagged on test_e, test_f)"
                    .to_string()
            ),
        ]
    );
}

#[test]
fn malformed_coverage_files_are_errors() {
    let scratch = tempfile::tempdir().unwrap();
    let cases = [
        ("a.txt", "x", "must be JUnit XML"),
        (
            "b.json",
            r#"{"kind": "intent.acceptance_report", "results": []}"#,
            "expected `intent.external_coverage`",
        ),
        (
            "c.json",
            r#"{"kind": "intent.external_coverage", "results": [{"clause": "A/b", "test": "t", "status": "green"}]}"#,
            "unknown variant `green`",
        ),
    ];
    for (name, text, needle) in cases {
        let err = load_coverage(&write(scratch.path(), name, text))
            .unwrap_err()
            .to_string();
        assert!(err.contains(needle), "{name}: {err}");
    }
}

/// What each generated test of the Python binding came to, by its scenario.
fn run(m: &Manifest, of: &dyn Fn(&str) -> Option<TestResult>) -> Vec<TestResult> {
    let tests = m.tests.iter();
    tests
        .filter_map(|t| {
            Some(TestResult {
                name: t.name.clone(),
                ..of(&t.scenario)?
            })
        })
        .collect()
}

fn broke(stage: Stage) -> TestResult {
    TestResult {
        // The wording must not matter, not even this one.
        failure: Some("clause TransferSafe/debit violated: says who?".to_string()),
        stage: Some(stage),
        location: Some("bank.py:3".to_string()),
        ..TestResult::default()
    }
}

fn violates(clause: &str) -> TestResult {
    TestResult {
        failure: Some("KeyError: a teardown that broke as well".to_string()),
        stage: Some(Stage::Check),
        violated: Some(Violation {
            clause_id: clause.to_string(),
            message: "x".to_string(),
        }),
        ..TestResult::default()
    }
}

fn judged(m: &Manifest, results: &[TestResult], expect: Expect) -> AcceptanceReport {
    let runs = [BindingRun {
        manifest: m,
        results,
    }];
    build_report("transfer.intent", &runs, &[], GateMode::Lenient, expect)
}

fn clause<'a>(r: &'a AcceptanceReport, id: &str) -> &'a ClauseResult {
    r.clauses.iter().find(|c| c.id == id).unwrap()
}

/// A test that breaks says nothing about the implementation: no clause is
/// violated, none passes on the strength of its other scenarios, and the gate
/// fails in either mode.
#[test]
fn a_test_that_broke_violates_nothing_and_hides_behind_nothing() {
    let m = python_manifest();
    let happy_breaks = |s: &str| {
        Some(if s == "happy" {
            broke(Stage::Construct)
        } else {
            TestResult::default()
        })
    };
    let report = judged(&m, &run(&m, &happy_breaks), Expect::Pass);
    let debit = clause(&report, "TransferSafe/debit");
    assert_eq!(
        (debit.status, debit.gap),
        (ClauseStatus::Blocked, Some(Gap::Errored))
    );
    assert!(debit.scenarios > 0, "the examples did evaluate it");
    let failure = debit.failure.as_ref().unwrap();
    assert_eq!(
        (failure.origin, failure.stage, failure.location.as_deref()),
        (Origin::Error, Some(Stage::Construct), Some("bank.py:3"))
    );
    assert_eq!(debit.scenario.as_deref(), Some("happy"));
    assert_eq!(
        clause(&report, "TransferSafe/funds").status,
        ClauseStatus::Passed
    );
    assert_eq!(
        (report.summary.failed, report.summary.tests_errored),
        (0, 1)
    );
    assert_eq!(report.gate.verdict, Verdict::Fail);
    assert_eq!(report.gate.errored_tests.len(), 1);

    // Another binding that passes does not make up for it.
    let fine = all_pass(&m);
    let mut other = m.clone();
    other.binding_name = "other".to_string();
    let broken = run(&m, &happy_breaks);
    let runs = [
        BindingRun {
            manifest: &other,
            results: &fine,
        },
        BindingRun {
            manifest: &m,
            results: &broken,
        },
    ];
    let report = build_report(
        "transfer.intent",
        &runs,
        &[],
        GateMode::Lenient,
        Expect::Pass,
    );
    let debit = clause(&report, "TransferSafe/debit");
    assert_eq!(debit.status, ClauseStatus::Blocked);
    assert!(debit.failure.is_some());
    assert_eq!(report.gate.verdict, Verdict::Fail);
}

#[test]
fn a_violation_is_what_the_test_recorded_whatever_else_broke() {
    let m = python_manifest();
    let results = run(&m, &|s| {
        Some(match s {
            "happy" => violates("TransferSafe/debit"),
            "example[0]" => broke(Stage::Setup),
            _ => TestResult::default(),
        })
    });
    let report = judged(&m, &results, Expect::Pass);
    let debit = clause(&report, "TransferSafe/debit");
    assert_eq!(
        (debit.status, debit.gap, debit.detail.as_deref()),
        (
            ClauseStatus::Failed,
            Some(Gap::Violated),
            Some("clause TransferSafe/debit violated: x")
        )
    );
    assert_eq!(debit.failure.as_ref().unwrap().origin, Origin::Violation);
    assert_eq!(
        clause(&report, "TransferSafe/credit").gap,
        Some(Gap::Errored)
    );
}

#[test]
fn a_test_without_a_result_or_a_record_is_told_apart() {
    let m = python_manifest();
    let gap = |r: Option<TestResult>| {
        let results = run(&m, &|_| r.clone());
        let report = judged(&m, &results, Expect::Pass);
        let c = clause(&report, "TransferSafe/debit");
        assert_eq!(c.status, ClauseStatus::Blocked);
        assert_eq!(report.gate.verdict, Verdict::Fail);
        (c.gap.unwrap(), c.failure.as_ref().unwrap().origin)
    };
    assert_eq!(gap(None), (Gap::NotRun, Origin::Error));
    let silent = TestResult {
        failure: Some("clause TransferSafe/debit violated: x".to_string()),
        ..TestResult::default()
    };
    assert_eq!(gap(Some(silent)), (Gap::Unattributed, Origin::Unknown));
}

/// The red step: every generated test has to see its clause violated.
#[test]
fn expect_fail_passes_only_when_every_generated_test_saw_a_violation() {
    let m = python_manifest();
    let gate =
        |of: &dyn Fn(&str) -> Option<TestResult>| judged(&m, &run(&m, of), Expect::Fail).gate;
    let red = gate(&|_| Some(violates("TransferSafe/debit")));
    assert_eq!(red.verdict, Verdict::Pass);
    assert!(red.unexpected_passes.is_empty() && red.errored_tests.is_empty());

    // `AttributeError: module has no attribute 'transfer'` was red once.
    let missing = gate(&|_| Some(broke(Stage::Call)));
    assert_eq!(missing.verdict, Verdict::Fail);
    assert_eq!(missing.errored_tests.len(), m.tests.len());
    let one_broke = gate(&|s| {
        Some(if s == "happy" {
            broke(Stage::Construct)
        } else {
            violates("TransferSafe/debit")
        })
    });
    assert_eq!(one_broke.verdict, Verdict::Fail);

    let one_passes = gate(&|s| {
        Some(if s == "happy" {
            TestResult::default()
        } else {
            violates("TransferSafe/debit")
        })
    });
    assert_eq!(one_passes.verdict, Verdict::Fail);
    let happy = m.tests.iter().find(|t| t.scenario == "happy").unwrap();
    assert_eq!(
        one_passes.unexpected_passes,
        vec![format!("python:{}", happy.name)]
    );
    // Nothing ran: nothing was shown to fail.
    assert_eq!(gate(&|_| None).verdict, Verdict::Fail);
}

/// A hand-written test that fails has to say what that means.
#[test]
fn an_external_failure_is_a_violation_only_when_it_says_so() {
    let scratch = tempfile::tempdir().unwrap();
    let junit = write(
        scratch.path(),
        "e2e.xml",
        r#"<testsuite name="e2e">
<testcase name="silent"><properties><property name="intent" value="TransferSafe/debit"/></properties><failure message="KeyError: 'balance'">trace</failure></testcase>
<testcase name="setup"><properties><property name="intent" value="TransferSafe/credit"/></properties><error message="failed on setup">trace</error></testcase>
<testcase name="honest"><properties><property name="intent" value="TransferSafe/active"/><property name="intent" value="TransferSafe/positive"/><property name="intent.violated" value="TransferSafe/active"/></properties><failure message="took money">trace</failure></testcase>
</testsuite>"#,
    );
    let json = write(
        scratch.path(),
        "sim.json",
        r#"{"kind": "intent.external_coverage", "source": "sim", "results": [
            {"clause": "TransferSafe/funds", "test": "a", "status": "failed"},
            {"clause": "TransferSafe/frame", "test": "b", "status": "failed", "origin": "violation", "detail": "renamed the owner"},
            {"clause": "TransferSafe/no_overdraft", "test": "c", "status": "failed", "origin": "error", "stage": "setup"}
        ]}"#,
    );
    let external = [
        load_coverage(&junit).unwrap(),
        load_coverage(&json).unwrap(),
    ];
    let report = build_report(
        "transfer.intent",
        &[],
        &external,
        GateMode::Lenient,
        Expect::Pass,
    );
    let found: Vec<(&str, ClauseStatus, Option<Gap>, Option<Origin>)> = report
        .clauses
        .iter()
        .map(|c| {
            let origin = c.failure.as_ref().map(|f| f.origin);
            (c.id.as_str(), c.status, c.gap, origin)
        })
        .collect();
    use ClauseStatus::{Blocked, Failed};
    assert_eq!(
        found,
        vec![
            (
                "TransferSafe/active",
                Failed,
                Some(Gap::Violated),
                Some(Origin::Violation)
            ),
            (
                "TransferSafe/credit",
                Blocked,
                Some(Gap::Errored),
                Some(Origin::Error)
            ),
            (
                "TransferSafe/debit",
                Blocked,
                Some(Gap::Unattributed),
                Some(Origin::Unknown)
            ),
            (
                "TransferSafe/frame",
                Failed,
                Some(Gap::Violated),
                Some(Origin::Violation)
            ),
            (
                "TransferSafe/funds",
                Blocked,
                Some(Gap::Unattributed),
                Some(Origin::Unknown)
            ),
            (
                "TransferSafe/no_overdraft",
                Blocked,
                Some(Gap::Errored),
                Some(Origin::Error)
            ),
            ("TransferSafe/positive", Blocked, Some(Gap::Blocked), None),
        ]
    );
    assert_eq!(report.gate.verdict, Verdict::Fail);

    // A pass of the generated tests does not hide an unexplained failure.
    let m = python_manifest();
    let results = all_pass(&m);
    let runs = [BindingRun {
        manifest: &m,
        results: &results,
    }];
    let report = build_report(
        "transfer.intent",
        &runs,
        &external,
        GateMode::Lenient,
        Expect::Pass,
    );
    assert_eq!(clause(&report, "TransferSafe/debit").status, Blocked);
    assert_eq!(
        clause(&report, "TransferSafe/positive").status,
        ClauseStatus::Passed
    );
}
