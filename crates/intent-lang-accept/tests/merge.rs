//! R13 and R5 item 4: one report per intent file, merged by clause over
//! several bindings and external coverage.

use std::path::Path;

use intent_lang_accept::binding::load_binding;
use intent_lang_accept::codegen::{generate, Gap, GenRequest, Manifest, ManualItem};
use intent_lang_accept::coverage::{check_coverage, load_coverage, CoverageFormat};
use intent_lang_accept::report::{
    build_report, BindingRun, ClauseStatus, Expect, GateMode, TestResult, Verdict,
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
            failure: None,
            observed: Vec::new(),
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
            failure: (t.scenario == "happy").then(|| {
                "clause TransferSafe/debit violated: (sender.balance' == ...)".to_string()
            }),
            observed: Vec::new(),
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
<testcase classname="e2e" name="test_rejects_overdraft"><properties><property name="intent" value="TransferSafe/funds"/></properties><failure message="clause TransferSafe/funds: accepted an overdraft">trace</failure></testcase>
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

/// The red step: tests generated before the implementation must all fail.
#[test]
fn expect_fail_passes_only_when_every_generated_test_failed() {
    let python = python_manifest();
    let result = |name: &str, failure: Option<&str>| TestResult {
        name: name.to_string(),
        failure: failure.map(str::to_string),
        observed: Vec::new(),
    };
    let all_failed: Vec<TestResult> = python
        .tests
        .iter()
        .map(|t| {
            result(
                &t.name,
                Some("AttributeError: module has no attribute 'transfer'"),
            )
        })
        .collect();
    let mut one_passes = all_failed.clone();
    one_passes[0] = result(&python.tests[0].name, None);

    let gate = |results: &[TestResult], mode| {
        let runs = [BindingRun {
            manifest: &python,
            results,
        }];
        build_report("transfer.intent", &runs, &[], mode, Expect::Fail).gate
    };
    let red = gate(&all_failed, GateMode::Strict);
    assert_eq!(
        (red.verdict, red.unexpected_passes.len()),
        (Verdict::Pass, 0)
    );
    let red = gate(&all_failed, GateMode::Lenient);
    assert_eq!(red.verdict, Verdict::Pass);

    let green = gate(&one_passes, GateMode::Strict);
    assert_eq!(green.verdict, Verdict::Fail);
    assert_eq!(
        green.unexpected_passes,
        vec![format!("python:{}", python.tests[0].name)]
    );
    // Nothing ran: nothing was shown to fail.
    assert_eq!(gate(&[], GateMode::Strict).verdict, Verdict::Fail);
}
