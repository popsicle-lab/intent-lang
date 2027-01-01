//! R5 regression fixtures: one `transfer.intent`, one implementation per
//! adapter (`examples/acceptance`: Python, `go/`, `rust/`), each with a
//! defect switched on by `BANK_DEMO_BUGGY=1`. Every adapter must reach the
//! same verdict on every clause, with and without the defect.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name();
        if name == "target" || name == "intent-accept" || name == "__pycache__" {
            continue;
        }
        let dest = to.join(&name);
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            std::fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn tool_available(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// `true` when the adapter's toolchain is present; otherwise the case is
/// skipped, unless the named variable demands it (CI sets them).
fn toolchain(binding: &str) -> bool {
    let (available, require) = match binding.split('/').next() {
        Some("go") => (tool_available("go", &["version"]), "INTENT_REQUIRE_GO"),
        Some(python) if python.ends_with(".bind.toml") => (
            tool_available("python3", &["-m", "pytest", "--version"]),
            "INTENT_REQUIRE_PYTEST",
        ),
        _ => return true,
    };
    assert!(
        available || std::env::var_os(require).is_none(),
        "{require} is set but the toolchain for {binding} is unavailable"
    );
    available
}

fn run_report(scratch: &Path, binding: &str, buggy: bool) -> Value {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_intent"));
    cmd.current_dir(scratch)
        .args([
            "--format",
            "json",
            "accept",
            "run",
            "transfer.intent",
            "--binding",
            binding,
        ])
        .args(["--out", "out"]);
    if buggy {
        cmd.env("BANK_DEMO_BUGGY", "1");
    }
    let out = cmd.output().unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{binding}: no report ({e}):\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn clause_statuses(report: &Value) -> Vec<(String, String)> {
    report["clauses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_string(),
                c["status"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn expected(statuses: &[(&str, &str)]) -> Vec<(String, String)> {
    statuses
        .iter()
        .map(|(id, s)| (id.to_string(), s.to_string()))
        .collect()
}

#[test]
fn every_adapter_reaches_the_same_clause_verdicts_on_the_transfer_fixture() {
    let clean = expected(&[
        ("TransferSafe/active", "passed"),
        ("TransferSafe/credit", "passed"),
        ("TransferSafe/debit", "passed"),
        ("TransferSafe/example[0]", "passed"),
        ("TransferSafe/example[1]", "passed"),
        ("TransferSafe/frame", "passed"),
        ("TransferSafe/funds", "passed"),
        ("TransferSafe/no_overdraft", "passed"),
        ("TransferSafe/positive", "passed"),
    ]);
    // The defect debits one unit too much: it is attributed to `debit` and
    // to the examples' expected balances; clauses checked after `debit` in
    // the same tests are never evaluated and say so.
    let buggy = expected(&[
        ("TransferSafe/active", "passed"),
        ("TransferSafe/credit", "blocked"),
        ("TransferSafe/debit", "failed"),
        ("TransferSafe/example[0]", "failed"),
        ("TransferSafe/example[1]", "failed"),
        ("TransferSafe/frame", "blocked"),
        ("TransferSafe/funds", "passed"),
        ("TransferSafe/no_overdraft", "blocked"),
        ("TransferSafe/positive", "passed"),
    ]);
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(&root().join("examples/acceptance"), scratch.path());
    for binding in [
        "transfer.intent.bind.toml",
        "go/transfer.intent.bind.toml",
        "rust/transfer.intent.bind.toml",
    ] {
        if !toolchain(binding) {
            eprintln!("skipping {binding}: toolchain unavailable");
            continue;
        }
        let report = run_report(scratch.path(), binding, false);
        assert_eq!(
            clause_statuses(&report),
            clean,
            "{binding} without the defect"
        );
        let report = run_report(scratch.path(), binding, true);
        assert_eq!(clause_statuses(&report), buggy, "{binding} with the defect");
        let debit = report["clauses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "TransferSafe/debit")
            .unwrap();
        assert_eq!(
            debit["detail"],
            "clause TransferSafe/debit violated: (sender.balance' == (sender.balance - amount))",
            "{binding}"
        );
    }
}

/// `retention.intent` has one example and three conditional rules. The
/// defect ignores two of the conditions, which neither the example nor a
/// single feasible state shows: every adapter must run a scenario for each
/// way a condition can hold and blame exactly those two rules. A fourth rule
/// depends on the state afterwards; every adapter must record that it held.
#[test]
fn every_adapter_catches_an_implementation_that_ignores_a_condition() {
    let statuses = |due, failed_kept, kept| {
        expected(&[
            ("Reclaim/due", due),
            ("Reclaim/example[0]", "passed"),
            ("Reclaim/failed_kept", failed_kept),
            ("Reclaim/frame", "passed"),
            ("Reclaim/kept", kept),
            ("Reclaim/only_expired", "passed"),
        ])
    };
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(
        &root().join("examples/acceptance/retention"),
        scratch.path(),
    );
    for binding in [
        "retention.intent.bind.toml",
        "go/retention.intent.bind.toml",
        "rust/retention.intent.bind.toml",
    ] {
        if !toolchain(binding) {
            eprintln!("skipping {binding}: toolchain unavailable");
            continue;
        }
        let run = |buggy: Option<&str>| {
            let mut cmd = Command::new(env!("CARGO_BIN_EXE_intent"));
            cmd.current_dir(scratch.path())
                .args(["--format", "json", "accept", "run", "retention.intent"])
                .args(["--binding", binding, "--out", "out"]);
            if let Some(v) = buggy {
                cmd.env("RETENTION_DEMO_BUGGY", v);
            }
            let out = cmd.output().unwrap();
            let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                panic!("{binding}: {e}\n{}", String::from_utf8_lossy(&out.stderr))
            });
            (out.status.code(), report)
        };
        let (code, report) = run(None);
        assert_eq!(code, Some(0), "{binding}");
        assert_eq!(
            clause_statuses(&report),
            statuses("passed", "passed", "passed"),
            "{binding}"
        );
        assert_eq!(
            report["summary"]["conditions"]["branches_exercised"], 5,
            "{binding}"
        );
        let (code, report) = run(Some("1"));
        assert_eq!(code, Some(1), "{binding} with the defect");
        assert_eq!(
            clause_statuses(&report),
            statuses("passed", "failed", "failed"),
            "{binding} with the defect"
        );
    }
}

const ORIGIN: &str = "docs/protocol/samples/acceptance/origin";

/// `seats.intent` with every way a test can fail, switched on by SEATS_DEMO.
/// Only wrong behavior that was observed violates a clause, whatever the
/// language; everything else says where the test broke.
#[test]
fn every_adapter_tells_a_violated_clause_from_a_broken_test() {
    const CLAUSES: [&str; 6] = [
        "Reserve/counted",
        "Reserve/enough",
        "Reserve/example[0]",
        "Reserve/frame",
        "Reserve/open",
        "Reserve/taken",
    ];
    // Mode → violated, blocked behind a violation; the rest passes.
    let behavior: [(&str, &[&str], &[&str]); 6] = [
        ("", &[], &[]),
        (
            "noop",
            &[
                "Reserve/enough",
                "Reserve/example[0]",
                "Reserve/open",
                "Reserve/taken",
            ],
            &["Reserve/counted", "Reserve/frame"],
        ),
        (
            "wrong",
            &["Reserve/example[0]", "Reserve/taken"],
            &["Reserve/counted", "Reserve/frame"],
        ),
        ("accepts", &["Reserve/open"], &[]),
        (
            "refuses",
            &["Reserve/example[0]", "Reserve/taken"],
            &["Reserve/counted", "Reserve/frame"],
        ),
        ("half", &["Reserve/enough", "Reserve/open"], &[]),
    ];
    // Mode → stage, whether the error was raised somewhere. Go and Rust return
    // theirs.
    let broken = [
        ("setup", "setup", true),
        ("construct", "construct", true),
        ("read", "read-before", true),
        ("call", "call", true),
        ("other", "call", false),
        ("blind", "read-after", true),
        ("teardown", "teardown", true),
    ];
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(&root().join(ORIGIN), scratch.path());
    for (binding, source) in [
        ("seats.intent.bind.toml", "seats_demo.py"),
        ("go/seats.intent.bind.toml", "go/seats.go"),
        ("rust/seats.intent.bind.toml", "rust/src/lib.rs"),
    ] {
        if !toolchain(binding) {
            eprintln!("skipping {binding}: toolchain unavailable");
            continue;
        }
        let run = |mode: &str, expect: &str| {
            let out = Command::new(env!("CARGO_BIN_EXE_intent"))
                .current_dir(scratch.path())
                .env("SEATS_DEMO", mode)
                .args(["--format", "json", "accept", "run", "seats.intent"])
                .args(["--binding", binding, "--out", "out", "--gate", "lenient"])
                .args(["--expect", expect])
                .output()
                .unwrap();
            let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                panic!(
                    "{binding} {mode}: {e}\n{}",
                    String::from_utf8_lossy(&out.stderr)
                )
            });
            (out.status.code(), report)
        };
        let clauses = |r: &Value| r["clauses"].as_array().unwrap().clone();
        for (mode, violated, blocked) in behavior {
            let at = format!("{binding} {mode}");
            let (code, report) = run(mode, "pass");
            assert_eq!(code, Some(i32::from(!violated.is_empty())), "{at}");
            assert_eq!(report["summary"]["tests_errored"], 0, "{at}");
            assert_eq!(clauses(&report).len(), CLAUSES.len());
            for c in clauses(&report) {
                let id = c["id"].as_str().unwrap();
                let (status, gap, origin) = if violated.contains(&id) {
                    ("failed", "violated".into(), "violation".into())
                } else if blocked.contains(&id) {
                    ("blocked", "blocked".into(), Value::Null)
                } else {
                    ("passed", Value::Null, Value::Null)
                };
                assert_eq!(
                    (&c["status"], &c["gap"], &c["failure"]["origin"]),
                    (&status.into(), &gap, &origin),
                    "{at}: {c}"
                );
            }
            let taken = clauses(&report);
            let taken = taken.iter().find(|c| c["id"] == "Reserve/taken").unwrap();
            assert_eq!(
                taken["reason"]
                    .as_str()
                    .is_some_and(|r| r.contains("rejected")),
                mode == "refuses",
                "{at}: {taken}"
            );
        }
        for (mode, stage, located) in broken {
            let at = format!("{binding} {mode}");
            let (code, report) = run(mode, "pass");
            assert_eq!(code, Some(1), "{at}: a broken test fails the lenient gate");
            assert_eq!(report["summary"]["failed"], 0, "{at}");
            assert_eq!(
                report["summary"]["tests_errored"], report["summary"]["tests_run"],
                "{at}"
            );
            assert_eq!(clauses(&report).len(), CLAUSES.len());
            for c in clauses(&report) {
                let f = &c["failure"];
                assert_eq!(
                    (&c["status"], &c["gap"], &f["origin"], &f["stage"]),
                    (
                        &"blocked".into(),
                        &"errored".into(),
                        &"error".into(),
                        &stage.into()
                    ),
                    "{at}: {c}"
                );
                let place = f["location"].as_str();
                assert_eq!(
                    place.is_some_and(|p| p.starts_with(&format!("{source}:"))),
                    located || source.ends_with(".py"),
                    "{at}: {f}"
                );
            }
            let (code, report) = run(mode, "fail");
            assert_eq!(code, Some(1), "{at}: a broken test is no red step");
            assert_eq!(
                report["gate"]["errored_tests"].as_array().map(Vec::len),
                report["summary"]["tests_run"].as_u64().map(|n| n as usize),
                "{at}"
            );
        }
        let (code, report) = run("noop", "fail");
        assert_eq!(code, Some(0), "{binding}: {}", report["gate"]);
    }
}

/// A run that stops halfway leaves no report behind, least of all an old one,
/// and never exits like a failed gate.
#[test]
fn a_run_without_a_result_says_so_and_leaves_no_report() {
    let binding = "seats.intent.bind.toml";
    if !toolchain(binding) {
        return;
    }
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(&root().join(ORIGIN), scratch.path());
    let run = || {
        let out = Command::new(env!("CARGO_BIN_EXE_intent"))
            .current_dir(scratch.path())
            .args(["--format", "json", "accept", "run", "seats.intent"])
            .args(["--out", "out"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&out.stdout).unwrap();
        (out.status.code(), v)
    };
    let report = scratch.path().join("out/acceptance_report.json");
    let broken = [
        ("seats_demo.py", "raise ImportError('no driver')\n"),
        ("seats.intent", "intent {\n"),
        ("seats.intent", "intent A() { ensure a: 1 }\n"),
    ];
    for (file, text) in broken {
        let path = scratch.path().join(file);
        let good = std::fs::read_to_string(&path).unwrap();
        assert_eq!(run().0, Some(0));
        assert!(report.exists());
        std::fs::write(&path, text).unwrap();
        let (code, error) = run();
        assert_eq!(code, Some(2), "{file}: {error}");
        assert_eq!(error["kind"], "intent.error", "{file}");
        assert!(!report.exists(), "{file}");
        std::fs::write(&path, good).unwrap();
    }
}

/// R5 item 4 + R13: the bindings of every available adapter and a JUnit file
/// of hand-written tests in one run, one report merged by clause.
#[test]
fn one_run_merges_every_binding_and_external_coverage_by_clause() {
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(&root().join("examples/acceptance"), scratch.path());
    std::fs::write(
        scratch.path().join("e2e.xml"),
        r#"<testsuite name="e2e"><testcase name="test_transfer"><properties><property name="intent" value="TransferSafe/debit"/></properties></testcase></testsuite>"#,
    )
    .unwrap();
    let bindings: Vec<(&str, &str)> = [
        ("transfer.intent.bind.toml", "python"),
        ("go/transfer.intent.bind.toml", "go"),
        ("rust/transfer.intent.bind.toml", "rust"),
    ]
    .into_iter()
    .filter(|(b, _)| toolchain(b))
    .collect();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_intent"));
    cmd.current_dir(scratch.path()).args([
        "--format",
        "json",
        "accept",
        "run",
        "transfer.intent",
        "--out",
        "out",
        "--coverage",
        "e2e.xml",
    ]);
    for (b, _) in &bindings {
        cmd.args(["--binding", b]);
    }
    let out = cmd.output().unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();

    let mut expected_sources: Vec<String> = bindings.iter().map(|(_, n)| n.to_string()).collect();
    let source_names: Vec<&str> = report["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    expected_sources.push("e2e.xml".to_string());
    assert_eq!(source_names, expected_sources);

    let debit = report["clauses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "TransferSafe/debit")
        .unwrap();
    let per_source: Vec<(&str, &str)> = debit["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["source"].as_str().unwrap(), s["status"].as_str().unwrap()))
        .collect();
    let expected: Vec<(&str, &str)> = expected_sources
        .iter()
        .map(|s| (s.as_str(), "passed"))
        .collect();
    assert_eq!(per_source, expected);
    assert_eq!(debit["status"], "passed");
    // Each binding's manifest has its own directory.
    for (_, name) in &bindings {
        assert!(
            scratch
                .path()
                .join("out")
                .join(name)
                .join("acceptance_manifest.json")
                .is_file(),
            "{name}"
        );
    }
}

/// A coverage tag naming no clause stops the run before anything executes.
#[test]
fn dangling_coverage_tags_stop_the_run() {
    let scratch = tempfile::tempdir().unwrap();
    copy_dir(&root().join("examples/acceptance"), scratch.path());
    std::fs::write(
        scratch.path().join("t2.json"),
        r#"{"kind": "intent.external_coverage", "results": [{"clause": "TransferSafe/refund", "test": "test_refund", "status": "passed"}]}"#,
    )
    .unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_intent"))
        .current_dir(scratch.path())
        .args([
            "accept",
            "run",
            "transfer.intent",
            "--out",
            "out",
            "--coverage",
            "t2.json",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("B0008"), "{stderr}");
    assert!(
        !scratch.path().join("out").exists(),
        "nothing may be generated"
    );

    let check = Command::new(env!("CARGO_BIN_EXE_intent"))
        .current_dir(scratch.path())
        .args([
            "--format",
            "json",
            "accept",
            "check",
            "transfer.intent",
            "--coverage",
            "t2.json",
        ])
        .output()
        .unwrap();
    assert_eq!(check.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&check.stdout).unwrap();
    let codes: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["code"].as_str().unwrap())
        .collect();
    assert_eq!(codes, vec!["B0008"]);
}

/// The red step of a spec run: against a stub that does nothing every test
/// sees its clause violated (`--expect fail` passes). A stub that panics shows
/// no behavior at all, and against the real implementation the tests pass; the
/// gate fails for both and names the tests.
#[test]
fn expect_fail_accepts_a_stub_that_does_nothing_and_nothing_else() {
    let stubs = [
        (
            "transfer.intent.bind.toml",
            "bank_demo.py",
            "\n\ndef transfer(sender, receiver, amount):\n    BODY\n",
            ("raise NotImplementedError", "pass"),
        ),
        (
            "go/transfer.intent.bind.toml",
            "go/bank.go",
            "package bank\n\nimport \"errors\"\n\nvar ErrRejected = errors.New(\"transfer rejected\")\n\ntype Account struct {\n\tOwner   string\n\tBalance int64\n\tActive  bool\n}\n\nfunc Transfer(sender, receiver *Account, amount int64) error {\n\tBODY\n}\n",
            ("panic(\"not implemented\")", "return nil"),
        ),
        (
            "rust/transfer.intent.bind.toml",
            "rust/src/lib.rs",
            "pub struct Account { pub owner: String, pub balance: i64, pub active: bool }\n\npub enum TransferError { NonPositiveAmount, InsufficientFunds, InactiveAccount }\n\npub fn transfer(_: &mut Account, _: &mut Account, _: i64) -> Result<(), TransferError> {\n    BODY\n}\n",
            ("todo!()", "Ok(())"),
        ),
    ];
    for (binding, file, stub, (panics, does_nothing)) in stubs {
        if !toolchain(binding) {
            eprintln!("skipping {binding}: toolchain unavailable");
            continue;
        }
        let red = |scratch: &Path| {
            let out = Command::new(env!("CARGO_BIN_EXE_intent"))
                .current_dir(scratch)
                .args([
                    "--format",
                    "json",
                    "accept",
                    "run",
                    "transfer.intent",
                    "--binding",
                    binding,
                ])
                .args(["--out", "out", "--expect", "fail"])
                .output()
                .unwrap();
            let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
                panic!("{binding}: {e}\n{}", String::from_utf8_lossy(&out.stderr))
            });
            (out.status.code(), report["gate"].clone())
        };

        let finished = tempfile::tempdir().unwrap();
        copy_dir(&root().join("examples/acceptance"), finished.path());
        let (code, gate) = red(finished.path());
        assert_eq!(
            code,
            Some(1),
            "{binding}: a finished implementation fails the red step"
        );
        assert_eq!(
            (gate["expect"].as_str(), gate["verdict"].as_str()),
            (Some("fail"), Some("fail"))
        );
        assert_eq!(
            gate["unexpected_passes"].as_array().map(Vec::len),
            Some(9),
            "{binding}"
        );

        for (body, accepted) in [(panics, false), (does_nothing, true)] {
            let stubbed = tempfile::tempdir().unwrap();
            copy_dir(&root().join("examples/acceptance"), stubbed.path());
            let target = stubbed.path().join(file);
            let mut text = stub.replace("BODY", body);
            if file.ends_with(".py") {
                text.insert_str(0, &std::fs::read_to_string(&target).unwrap());
            }
            std::fs::write(&target, text).unwrap();
            let (code, gate) = red(stubbed.path());
            assert_eq!(code, Some(i32::from(!accepted)), "{binding} {body}: {gate}");
            assert!(gate.get("unexpected_passes").is_none(), "{binding}: {gate}");
            assert_eq!(
                gate["errored_tests"].as_array().map(Vec::len),
                (!accepted).then_some(9),
                "{binding} {body}: {gate}"
            );
        }
    }
}
