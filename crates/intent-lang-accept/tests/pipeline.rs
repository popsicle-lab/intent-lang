use std::path::Path;
use std::process::Command;

use intent_lang_accept::binding::{load_binding, Adapter, RejectSignal};
use intent_lang_accept::codegen::{generate, GenOutput, GenRequest};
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

fn gen_demo(out: &Path) -> GenOutput {
    let (prog, binding) = load_demo();
    generate(&GenRequest {
        prog: &prog,
        binding: &binding,
        intent_file: &demo_dir().join("transfer.intent"),
        binding_file: &demo_dir().join("transfer.intent.bind.toml"),
        out_dir: out,
    })
    .unwrap()
}

#[test]
fn binding_parses_and_validates() {
    let (_, binding) = load_demo();
    assert_eq!(binding.meta.adapter, Adapter::PythonPytest);
    assert!(binding.types.contains_key("Account"));
    assert!(binding.state.contains_key("Account.balance"));
    let op = &binding.ops["TransferSafe"];
    assert_eq!(
        op.reject,
        Some(RejectSignal::Raises {
            error_type: "bank_demo.TransferError".to_string()
        })
    );
}

#[test]
fn codegen_embeds_clause_ids_and_covers_scenarios() {
    let gen = gen_demo(Path::new("intent-accept"));

    // Clause IDs must be embedded in assert messages (D9).
    assert!(gen.test_code.contains("clause TransferSafe/debit violated"));
    assert!(gen
        .test_code
        .contains("clause TransferSafe/credit violated"));
    // Frame assertion (D2).
    assert!(gen.test_code.contains("TransferSafe/frame"));
    // Reject tests for all three `else reject` requires (D3).
    assert!(gen
        .test_code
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
    let gen = gen_demo(Path::new("intent-accept"));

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
    let scratch = tempfile::tempdir().unwrap();
    let out = scratch.path();
    let gen = gen_demo(out);
    let test_file = out.join("test_acceptance.py");
    std::fs::write(&test_file, &gen.test_code).unwrap();

    let junit = out.join("junit.xml");
    let status = Command::new("python3")
        .args(["-m", "pytest", "-q", "-p", "no:cacheprovider"])
        .arg(&test_file)
        .arg(format!("--junit-xml={}", junit.display()))
        .env("BANK_DEMO_BUGGY", "1")
        .current_dir(out)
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
    let bind_dir = tempfile::tempdir().unwrap();
    let binding_file = bind_dir.path().join("transfer.intent.bind.toml");
    std::fs::copy(demo_dir().join("transfer.intent.bind.toml"), &binding_file).unwrap();
    let gen = generate(&GenRequest {
        prog: &prog,
        binding: &binding,
        intent_file: &demo_dir().join("transfer.intent"),
        binding_file: &binding_file,
        out_dir: Path::new("intent-accept"),
    })
    .unwrap();
    let at = |d: &Path| {
        let d = d.canonicalize().unwrap();
        gen.test_code
            .find(&format!("sys.path.insert(0, {:?})", d.to_string_lossy()))
            .unwrap_or_else(|| panic!("{} not on sys.path:\n{}", d.display(), gen.test_code))
    };
    // Inserted last at index 0 = highest precedence.
    assert!(at(demo_dir()) < at(bind_dir.path()));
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
    let gen = gen_demo(&rel);
    std::fs::write(&gen.test_path, &gen.test_code).unwrap();
    let results = intent_lang_accept::adapter::run_tests(&gen.manifest, &rel).expect("pytest runs");
    // Best-effort cleanup; a leftover directory under target/ is harmless.
    let _ = std::fs::remove_dir_all(&rel);
    assert_eq!(results.len(), gen.manifest.tests.len());
    assert!(results.iter().all(|r| r.failure.is_none()), "{results:?}");
}

/// Forms an adapter cannot generate, and `{world}` without a fixture, are
/// binding errors found before any code is generated.
#[test]
fn binding_check_rejects_forms_the_adapter_cannot_generate() {
    use intent_lang_accept::check::check_binding;
    let (prog, _) = load_demo();
    let base = r#"
        [types.Account]
        construct = "Account({owner}, {balance}, {active})"
    "#;
    let cases = [
        (
            "go adapter with a Python reject signal",
            "[meta]\nintent_file = \"x\"\nadapter = \"go-test\"\ntarget = \".\"\n[ops.TransferSafe]\ncall = \"Transfer({sender}, {receiver}, {amount})\"\nreject_signal = \"raises\"\nerror_type = \"E\"",
            vec![("B0007", "ops.TransferSafe")],
        ),
        (
            "async fixture under go-test",
            "[meta]\nintent_file = \"x\"\nadapter = \"go-test\"\ntarget = \".\"\n[fixture]\nsetup = \"newWorld(t)\"\nasync = true\n[ops.TransferSafe]\ncall = \"T()\"",
            vec![("B0007", "fixture.async")],
        ),
        (
            "{world} without a fixture",
            "[meta]\nintent_file = \"x\"\nadapter = \"rust-cargo\"\ntarget = \".\"\n[ops.TransferSafe]\ncall = \"{world}.transfer()\"",
            vec![("B0003", "ops.TransferSafe")],
        ),
        (
            "teardown naming a parameter, unknown enum",
            "[meta]\nintent_file = \"x\"\nadapter = \"rust-cargo\"\ntarget = \".\"\n[fixture]\nsetup = \"w()\"\nteardown = \"{sender}.close()\"\n[enums.Ghost]\nvariant = \"Ghost::{variant}\"\n[ops.TransferSafe]\ncall = \"{world}.transfer()\"",
            vec![("B0002", "enums.Ghost"), ("B0003", "fixture.teardown")],
        ),
    ];
    for (what, meta, expected) in cases {
        let binding: intent_lang_accept::binding::Binding =
            toml::from_str(&format!("{meta}\n{base}")).unwrap();
        let found: Vec<(&str, String)> = check_binding(&prog, &binding, true)
            .findings
            .into_iter()
            .map(|f| (f.code, f.entry))
            .collect();
        let expected: Vec<(&str, String)> = expected
            .into_iter()
            .map(|(c, e)| (c, e.to_string()))
            .collect();
        assert_eq!(found, expected, "{what}");
    }
}
