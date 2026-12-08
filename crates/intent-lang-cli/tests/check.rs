//! What a gate reads from `intent check`: the exit code, `ok`, the summary
//! line and the result names.

use std::process::Command;

use serde_json::Value;

const SKIPPED_THEOREM: &str = "tests/fixtures/check/skipped-theorem.intent";

/// Exit code and stdout of `intent <args>`, run from this crate's directory
/// with colors off so text output compares as plain text.
fn intent(args: &[&str]) -> (Option<i32>, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_intent"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("NO_COLOR", "1")
        .args(args)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8(out.stdout).unwrap())
}

fn json(stdout: &str) -> Value {
    serde_json::from_str(stdout).unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {stdout}"))
}

/// A theorem the verifier skips is not proved: the summary says so, and
/// `--strict` fails on it.
#[test]
fn a_skipped_theorem_is_flagged_and_fails_strict() {
    let (code, stdout) = intent(&["check", SKIPPED_THEOREM]);
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout.lines().rev().find(|l| !l.is_empty()),
        Some(
            "  ⚠️ 1 file(s): 2 verified, 0 failed, 0 unknown, 0 error, 0 self-contradictory, \
             1 skipped, 0 asis-skipped; 0 error diagnostic(s), 0 warning(s)"
        )
    );

    let (code, stdout) = intent(&["--format", "json", "check", "--strict", SKIPPED_THEOREM]);
    assert_eq!(code, Some(1));
    let report = json(&stdout);
    assert_eq!(report["ok"], Value::Bool(false));
    assert_eq!(report["summary"]["skipped"], Value::from(1));
}

/// The kind is a field of its own, so the name does not repeat it.
#[test]
fn result_names_do_not_repeat_the_kind() {
    let (_, stdout) = intent(&["--format", "json", "check", SKIPPED_THEOREM]);
    let report = json(&stdout);
    let results: Vec<(String, String)> = report["files"][0]["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            (
                r["kind"].as_str().unwrap().to_string(),
                r["name"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        results,
        vec![
            ("intent".to_string(), "Deposit".to_string()),
            (
                "theorem".to_string(),
                "NonNegativeStaysNonNegative".to_string()
            ),
            ("example".to_string(), "Deposit \"deposit ten\"".to_string()),
        ]
    );
}
