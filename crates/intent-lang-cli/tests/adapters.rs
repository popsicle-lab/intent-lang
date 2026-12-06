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
    let (available, require) = match binding {
        "go/transfer.intent.bind.toml" => (tool_available("go", &["version"]), "INTENT_REQUIRE_GO"),
        "transfer.intent.bind.toml" => (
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

fn clause_statuses(scratch: &Path, binding: &str, buggy: bool) -> Vec<(String, String)> {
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
    let report: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{binding}: no report ({e}):\n{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    });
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
        assert_eq!(
            clause_statuses(scratch.path(), binding, false),
            clean,
            "{binding} without the defect"
        );
        assert_eq!(
            clause_statuses(scratch.path(), binding, true),
            buggy,
            "{binding} with the defect"
        );
    }
}
