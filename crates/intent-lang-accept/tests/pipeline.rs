use std::path::Path;
use std::process::Command;

use intent_lang_accept::binding::load_binding;
use intent_lang_accept::codegen::generate;
use intent_lang_accept::report::{build_report, parse_junit, GateMode, TestResult};
use intent_lang_syntax::parse;

fn demo_dir() -> &'static Path {
    Path::new("../../examples/acceptance")
}

fn load_demo() -> (
    intent_lang_syntax::ast::Program,
    intent_lang_accept::binding::Binding,
) {
    let src = std::fs::read_to_string(demo_dir().join("transfer.intent")).unwrap();
    let prog = parse(&src).unwrap();
    let binding = load_binding(&demo_dir().join("transfer.intent.bind.toml")).unwrap();
    (prog, binding)
}

#[test]
fn binding_parses_and_validates() {
    let (_, binding) = load_demo();
    assert_eq!(binding.meta.adapter, "python-pytest");
    assert!(binding.types.contains_key("Account"));
    assert!(binding.state.contains_key("Account.balance"));
    let op = &binding.ops["TransferSafe"];
    assert_eq!(op.reject_signal.as_deref(), Some("raises"));
}

#[test]
fn codegen_embeds_clause_ids_and_covers_scenarios() {
    let (prog, binding) = load_demo();
    let gen = generate(
        &prog,
        &binding,
        "transfer.intent",
        "b.toml",
        &[".".to_string()],
    );

    // Clause IDs must be embedded in assert messages (D9).
    assert!(gen
        .pytest_code
        .contains("clause TransferSafe/debit violated"));
    assert!(gen
        .pytest_code
        .contains("clause TransferSafe/credit violated"));
    // Frame assertion (D2).
    assert!(gen.pytest_code.contains("TransferSafe/frame"));
    // Reject tests for all three `else reject` requires (D3).
    assert!(gen
        .pytest_code
        .contains("pytest.raises(bank_demo.TransferError)"));
    // One reject test per way a rule can fail: `active` is `sender.active && receiver.active`,
    // so it gets two (sender inactive, receiver inactive).
    let rejects_for = |id: &str| {
        gen.manifest
            .tests
            .iter()
            .filter(|t| t.expect_reject && t.clause_ids.iter().any(|c| c == id))
            .count()
    };
    // `amount > 0` fails two ways: amount == 0 and amount < 0.
    assert_eq!(rejects_for("TransferSafe/positive"), 2);
    assert_eq!(rejects_for("TransferSafe/funds"), 1);
    assert_eq!(rejects_for("TransferSafe/active"), 2);
    // Example tests come first (D5).
    assert!(gen.manifest.tests[0].scenario.starts_with("example"));
    // Goal rollup input present (D9).
    assert!(gen
        .manifest
        .goal_clauses
        .contains_key("转账绝不能凭空创造或销毁资金"));
    // No manual items in this fully-bound, quantifier-free demo.
    assert!(
        gen.manifest.manual_items.is_empty(),
        "{:?}",
        gen.manifest.manual_items
    );
}

#[test]
fn report_attributes_failure_to_blamed_clause_only() {
    let (prog, binding) = load_demo();
    let gen = generate(
        &prog,
        &binding,
        "transfer.intent",
        "b.toml",
        &[".".to_string()],
    );

    // Simulate: happy test failed at the debit assert.
    let results: Vec<TestResult> = gen
        .manifest
        .tests
        .iter()
        .map(|t| TestResult {
            name: t.name.clone(),
            failure: if t.scenario == "happy" {
                Some(
                    "AssertionError: clause TransferSafe/debit violated: (sender.balance' == (sender.balance - amount))"
                        .to_string(),
                )
            } else {
                None
            },
        })
        .collect();

    let report = build_report(&gen.manifest, &results, GateMode::Strict);
    let debit = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/debit")
        .unwrap();
    assert_eq!(debit.status, "failed");
    // credit passed in example tests, so it stays passed (evaluated there).
    let credit = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/credit")
        .unwrap();
    assert_eq!(credit.status, "passed");
    assert_eq!(report.gate.verdict, "fail");
}

#[test]
fn junit_parser_handles_pass_and_failure() {
    let xml = r#"<?xml version="1.0"?><testsuites><testsuite>
<testcase classname="t" name="test_ok" time="0.001" />
<testcase classname="t" name="test_bad" time="0.002"><failure message="AssertionError: clause X/debit violated">trace</failure></testcase>
</testsuite></testsuites>"#;
    let results = parse_junit(xml);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0].name, "test_ok");
    assert!(results[0].failure.is_none());
    assert_eq!(results[1].name, "test_bad");
    assert!(results[1].failure.as_ref().unwrap().contains("X/debit"));
}

fn pytest_available() -> bool {
    Command::new("python3")
        .args(["-m", "pytest", "--version"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// M-A1 self-bootstrap acceptance criterion (RFC §5): with the seeded bug
/// the report must attribute the failure to the exact ensure clause ID
/// and the gate must fail. Skipped when python3/pytest is unavailable.
#[test]
fn seeded_bug_is_attributed_to_debit_clause() {
    if !pytest_available() {
        assert!(
            std::env::var_os("INTENT_REQUIRE_PYTEST").is_none(),
            "INTENT_REQUIRE_PYTEST is set but python3 -m pytest is unavailable"
        );
        eprintln!("skipping: python3/pytest not available");
        return;
    }
    let (prog, binding) = load_demo();
    let source_dir = demo_dir().canonicalize().unwrap();
    let gen = generate(
        &prog,
        &binding,
        "transfer.intent",
        "b.toml",
        &[source_dir.to_string_lossy().into_owned()],
    );

    let out = std::env::temp_dir().join("intent-accept-selftest");
    std::fs::create_dir_all(&out).unwrap();
    let test_file = out.join("test_acceptance.py");
    std::fs::write(&test_file, &gen.pytest_code).unwrap();

    let junit = out.join("junit.xml");
    let status = Command::new("python3")
        .args(["-m", "pytest", "-q", "-p", "no:cacheprovider"])
        .arg(&test_file)
        .arg(format!("--junit-xml={}", junit.display()))
        .env("BANK_DEMO_BUGGY", "1")
        .current_dir(&out)
        .output()
        .unwrap();
    assert_eq!(
        status.status.code(),
        Some(1),
        "pytest should report failures"
    );

    let xml = std::fs::read_to_string(&junit).unwrap();
    let results = parse_junit(&xml);
    let report = build_report(&gen.manifest, &results, GateMode::Strict);

    let debit = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/debit")
        .expect("debit clause in report");
    assert_eq!(
        debit.status, "failed",
        "bug must be attributed to TransferSafe/debit"
    );
    assert!(
        debit
            .detail
            .as_ref()
            .unwrap()
            .contains("TransferSafe/debit"),
        "failure detail should carry the clause ID"
    );
    // credit is only reached after debit passes → honest `blocked`, not green.
    let credit = report
        .clauses
        .iter()
        .find(|c| c.id == "TransferSafe/credit")
        .unwrap();
    assert_eq!(credit.status, "blocked");
    assert_eq!(report.gate.verdict, "fail");
}

/// R11: dead binding entries and unbound intents are found statically.
#[test]
fn binding_check_finds_dead_entries_and_unbound_intents() {
    use intent_lang_accept::check::check_binding;
    let (prog, mut binding) = load_demo();
    assert!(
        check_binding(&prog, &binding, true).ok,
        "the demo binding is clean"
    );

    let extra: intent_lang_accept::binding::Binding = toml::from_str(
        r#"
        [meta]
        intent_file = "x"
        adapter = "python-pytest"
        target = "x"
        [state."Account.nope"]
        read = "{self}.nope"
        [ops.NoSuchIntent]
        call = "bank_demo.nothing()"
        [types.Ghost]
        construct = "bank_demo.Ghost()"
        "#,
    )
    .unwrap();
    binding.state.extend(extra.state);
    binding.ops.extend(extra.ops);
    binding.types.extend(extra.types);
    let r = check_binding(&prog, &binding, false);
    let codes: Vec<&str> = r.findings.iter().map(|f| f.code).collect();
    assert_eq!(codes, vec!["B0001", "B0002", "B0004"], "{:#?}", r.findings);
    assert_eq!(r.summary.dead_entries, 3);

    // Renaming the intent in the requirements without touching the binding.
    let (prog, binding) = load_demo();
    let src = std::fs::read_to_string(demo_dir().join("transfer.intent"))
        .unwrap()
        .replace("TransferSafe", "TransferChecked");
    let renamed = intent_lang_syntax::parse(&src).unwrap();
    let _ = prog;
    let r = check_binding(&renamed, &binding, true);
    let codes: Vec<&str> = r.findings.iter().map(|f| f.code).collect();
    assert_eq!(codes, vec!["B0001", "B0005"], "{:#?}", r.findings);
    assert!(!r.ok);
}

/// The wiring module usually sits next to the binding, not the requirements:
/// the binding's directory must be on sys.path, ahead of the intent file's.
#[test]
fn binding_directory_takes_precedence_on_sys_path() {
    let (prog, binding) = load_demo();
    let gen = generate(
        &prog,
        &binding,
        "transfer.intent",
        "b.toml",
        &["/w/bind".to_string(), "/w/req".to_string()],
    );
    let at = |d: &str| {
        gen.pytest_code
            .find(&format!("sys.path.insert(0, {d:?})"))
            .expect(d)
    };
    // Inserted last at index 0 = highest precedence.
    assert!(at("/w/req") < at("/w/bind"), "{}", &gen.pytest_code[..400]);
}

/// `accept run --out <relative>` ran pytest inside the output directory with
/// the relative path, so pytest looked for out/out/test_acceptance.py.
#[test]
fn run_pytest_accepts_relative_paths() {
    if !pytest_available() {
        assert!(
            std::env::var_os("INTENT_REQUIRE_PYTEST").is_none(),
            "INTENT_REQUIRE_PYTEST is set but python3 -m pytest is unavailable"
        );
        eprintln!("skipping: python3/pytest not available");
        return;
    }
    let rel = std::path::PathBuf::from(format!("target/rel-out-{}", std::process::id()));
    std::fs::create_dir_all(&rel).unwrap();
    std::fs::write(rel.join("test_ok.py"), "def test_ok():\n    assert True\n").unwrap();
    let xml =
        intent_lang_accept::report::run_pytest(&rel.join("test_ok.py"), &rel).expect("pytest runs");
    assert!(xml.contains("testcase"), "{xml}");
    let _ = std::fs::remove_dir_all(&rel);
}
