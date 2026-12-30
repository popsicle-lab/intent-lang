//! Protocol conformance: every artifact documented in
//! `docs/protocol/artifacts.md` has the same field paths as the real output
//! of its command (R3). The document is the contract downstream consumers
//! code against; this test is what keeps it true.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const F: &str = "crates/intent-lang-cli/tests/fixtures/protocol";
const ACC: &str = "examples/acceptance/transfer.intent";
const CONDITIONAL: &str = "examples/acceptance/retention/retention.intent";

/// Paths whose object keys are data (dimension names, fact kinds, named
/// annotation arguments), not schema.
const OPAQUE: &[&str] = &[
    "coverages[].uncovered[]",
    "coverages[].witnessed_by",
    "parsed",
    "statuses",
    "files[].types[].annotations[].args[]",
    "files[].enums[].annotations[].args[]",
    "files[].functions[].annotations[].args[]",
    "files[].intents[].annotations[].args[]",
    "files[].safeties[].annotations[].args[]",
    "files[].goals[].annotations[].args[]",
    "goal_clauses",
    "counterexamples[].objects",
    "counterexamples[].steps[].objects",
    "stats.operations",
    "summary.gaps",
    "summary.operations.undetermined_reasons",
    "diff.summary.operations.undetermined_reasons",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn paths(v: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    if OPAQUE.contains(&prefix) {
        return;
    }
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let p = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                out.insert(p.clone());
                paths(x, &p, out);
            }
        }
        Value::Array(xs) => {
            for x in xs {
                paths(x, &format!("{prefix}[]"), out);
            }
        }
        _ => {}
    }
}

fn key_paths(v: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    paths(v, "", &mut out);
    out
}

/// `kind` → the first ```json block of its `## \`kind\`` section.
fn documented() -> Vec<(String, Value)> {
    let doc = std::fs::read_to_string(root().join("docs/protocol/artifacts.md")).unwrap();
    let mut out = Vec::new();
    for section in doc.split("\n## `").skip(1) {
        let kind = section.split('`').next().unwrap().to_string();
        let Some(start) = section.find("```json\n") else {
            continue;
        };
        let body = &section[start + 8..];
        let end = body.find("\n```").unwrap();
        let v: Value = serde_json::from_str(&body[..end])
            .unwrap_or_else(|e| panic!("{kind}: example is not valid JSON: {e}"));
        out.push((kind, v));
    }
    out
}

fn intent(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_intent"))
        .current_dir(root())
        .arg("--format")
        .arg("json")
        .args(args)
        .output()
        .unwrap();
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{args:?}: stdout is not JSON ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    })
}

/// Can the artifact `kind`, which needs pytest, be produced here?
fn pytest(kind: &str) -> bool {
    let available = Command::new("python3")
        .args(["-m", "pytest", "--version"])
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        available || std::env::var_os("INTENT_REQUIRE_PYTEST").is_none(),
        "INTENT_REQUIRE_PYTEST is set but python3 -m pytest is unavailable"
    );
    if !available {
        eprintln!("skipping {kind}: python3/pytest not available");
    }
    available
}

fn actual(kind: &str, scratch: &Path) -> Option<Value> {
    let s = scratch.to_str().unwrap();
    Some(match kind {
        "intent.check_report" => intent(&["check", &format!("{F}/program")]),
        "intent.symbols" => intent(&["symbols", &format!("{F}/program")]),
        "intent.coverage_report" => {
            intent(&["coverage", "examples/requirements/access-control.intent"])
        }
        "intent.testspec" => intent(&["testspec", ACC]),
        "intent.diff" => intent(&["diff", &format!("{F}/diff-old"), &format!("{F}/diff-new")]),
        "intent.impact" => intent(&["impact", &format!("{F}/diff-old"), &format!("{F}/diff-new")]),
        "intent.explanation" => intent(&[
            "explain",
            "examples/requirements/billing.intent",
            "Transfer",
        ]),
        "intent.trace_report" => intent(&["trace", "examples/plc4x/plc4x.intent"]),
        "intent.exploration" => intent(&[
            "explore",
            "examples/explore/estop/estop.intent",
            "--without",
            "ApplyControl/newer",
        ]),
        "intent.replay" => {
            if !pytest(kind) {
                return None;
            }
            let trace = scratch.join("trace.json");
            let exploration = actual("intent.exploration", scratch)?;
            std::fs::write(&trace, exploration.to_string()).unwrap();
            intent(&["replay", trace.to_str().unwrap(), "--out", s])
        }
        "intent.error" => intent(&["testspec", &format!("{F}/broken.intent")]),
        "intent.binding_check" => intent(&[
            "accept",
            "check",
            ACC,
            "--binding",
            &format!("{F}/transfer-dead.bind.toml"),
            "--strict",
        ]),
        "intent.acceptance_manifest" => {
            Command::new(env!("CARGO_BIN_EXE_intent"))
                .current_dir(root())
                .args(["accept", "gen", CONDITIONAL, "--out", s])
                .output()
                .unwrap();
            serde_json::from_str(
                &std::fs::read_to_string(scratch.join("python").join("acceptance_manifest.json"))
                    .unwrap(),
            )
            .unwrap()
        }
        "intent.acceptance_report" => {
            if !pytest(kind) {
                return None;
            }
            intent(&[
                "accept",
                "run",
                CONDITIONAL,
                "--out",
                s,
                "--coverage",
                &format!("{F}/coverage.json"),
            ])
        }
        other => {
            panic!("artifacts.md documents `{other}`, which this test does not know how to produce")
        }
    })
}

#[test]
fn documented_artifacts_match_real_output() {
    let scratch = std::env::temp_dir().join(format!("intent-protocol-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let docs = documented();
    assert!(
        docs.len() >= 12,
        "expected every artifact to be documented, found {}",
        docs.len()
    );
    let mut failures = Vec::new();
    for (kind, example) in &docs {
        assert_eq!(
            example["kind"],
            Value::String(kind.clone()),
            "example under `{kind}` has another kind"
        );
        let Some(real) = actual(kind, &scratch) else {
            continue;
        };
        assert_eq!(
            real["kind"],
            Value::String(kind.clone()),
            "command for `{kind}` emitted another kind"
        );
        assert_eq!(
            real["schema_version"], example["schema_version"],
            "{kind}: schema_version"
        );
        let (doc, out) = (key_paths(example), key_paths(&real));
        let undocumented: Vec<_> = out.difference(&doc).collect();
        let missing: Vec<_> = doc.difference(&out).collect();
        if !undocumented.is_empty() || !missing.is_empty() {
            failures.push(format!("{kind}:\n  emitted but not documented: {undocumented:?}\n  documented but not emitted: {missing:?}"));
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(
        failures.is_empty(),
        "artifacts.md is out of date (regenerate with scripts/protocol-examples.py):\n{}",
        failures.join("\n")
    );
}
