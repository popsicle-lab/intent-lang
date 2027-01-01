//! `intent replay`: the counterexample of a requirement with a rule left out
//! must break an implementation with the same defect, and only that one.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The sources of `examples/explore/<name>` in a scratch directory.
fn scratch(name: &str) -> tempfile::TempDir {
    fn copy(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
            let name = e.file_name();
            if ["target", "__pycache__", "intent-replay"]
                .iter()
                .any(|n| name == *n)
            {
                continue;
            }
            if e.file_type().unwrap().is_dir() {
                copy(&e.path(), &to.join(name));
            } else {
                std::fs::copy(e.path(), to.join(name)).unwrap();
            }
        }
    }
    let dir = tempfile::tempdir().unwrap();
    copy(&root().join("examples/explore").join(name), dir.path());
    dir
}

fn intent(dir: &Path, args: &[&str], env: Option<&str>) -> (Option<i32>, Value) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_intent"));
    cmd.current_dir(dir).args(["--format", "json"]).args(args);
    for v in ["ESTOP_DEMO_BUGGY", "ORDERS_DEMO_BUGGY"] {
        cmd.env_remove(v);
    }
    if let Some(v) = env {
        cmd.env(v, "1");
    }
    let out = cmd.output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let json = serde_json::from_str(&text).unwrap_or_else(|e| {
        panic!(
            "{args:?}: {e}\n{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out.status.code(), json)
}

fn trace(dir: &Path, file: &str, without: &str) {
    let (code, json) = intent(dir, &["explore", file, "--without", without], None);
    assert_eq!(code, Some(1), "{json}");
    std::fs::write(dir.join("trace.json"), json.to_string()).unwrap();
}

fn tool(program: &str, args: &[&str], require: &str) -> bool {
    let ok = Command::new(program)
        .args(args)
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        ok || std::env::var_os(require).is_none(),
        "{require} is set but {program} is unavailable"
    );
    ok
}

fn python() -> bool {
    tool(
        "python3",
        &["-m", "pytest", "--version"],
        "INTENT_REQUIRE_PYTEST",
    )
}

#[test]
fn every_adapter_reproduces_the_late_release_and_clears_the_fix() {
    let dir = scratch("estop");
    trace(dir.path(), "estop.intent", "ApplyControl/newer");
    let bindings = [
        ("estop.intent.bind.toml", python()),
        (
            "go/estop.intent.bind.toml",
            tool("go", &["version"], "INTENT_REQUIRE_GO"),
        ),
        ("rust/estop.intent.bind.toml", true),
    ];
    for (binding, available) in bindings {
        if !available {
            eprintln!("skipping {binding}: toolchain unavailable");
            continue;
        }
        let args = [
            "replay",
            "trace.json",
            "--binding",
            binding,
            "--rule",
            "StopIsNotUndone/invariant[0]",
        ];
        let (code, r) = intent(dir.path(), &args, Some("ESTOP_DEMO_BUGGY"));
        let r = &r["replays"][0];
        assert_eq!(code, Some(1), "{binding}: {r}");
        assert_eq!(r["verdict"], "reproduced", "{binding}: {r}");
        assert_eq!(r["violated_at"], 6, "{binding}");
        assert_eq!(r["first_divergence"], Value::Null, "{binding}: {r}");
        assert_eq!(r["unobserved"], serde_json::json!([]), "{binding}");

        let (code, r) = intent(dir.path(), &args, None);
        let r = &r["replays"][0];
        assert_eq!(code, Some(0), "{binding}: {r}");
        assert_eq!(r["verdict"], "not-reproduced", "{binding}");
        assert_eq!(r["holds"], true, "{binding}");
        assert_eq!(
            r["first_divergence"],
            serde_json::json!({
                "step": 6, "path": "outcome", "expected": "applied", "observed": "rejected",
            }),
            "{binding}"
        );
        assert_eq!(r["steps"].as_array().unwrap().len(), 6, "{binding}");
    }
    // No test that always passes is left among the implementation's own.
    assert!(!dir.path().join("go/estop_intent_replay_test.go").exists());
    assert!(!dir
        .path()
        .join("rust/tests/estop_intent_replay.rs")
        .exists());
}

#[test]
fn the_order_example_is_told_apart_too() {
    if !python() {
        return;
    }
    let dir = scratch("orders");
    trace(dir.path(), "orders.intent", "Ship/still_wanted");
    let (code, r) = intent(
        dir.path(),
        &["replay", "trace.json"],
        Some("ORDERS_DEMO_BUGGY"),
    );
    assert_eq!(
        (code, &r["replays"][0]["verdict"]),
        (Some(1), &"reproduced".into())
    );
    let (code, r) = intent(dir.path(), &["replay", "trace.json"], None);
    assert_eq!(
        (code, &r["replays"][0]["verdict"]),
        (Some(0), &"not-reproduced".into())
    );
}

/// What cannot be done or seen is said, never filled in from the model.
#[test]
fn a_replay_that_cannot_be_judged_says_so() {
    if !python() {
        return;
    }
    let dir = scratch("orders");
    let path = |f: &str| dir.path().join(f);
    let binding = std::fs::read_to_string(path("orders.intent.bind.toml")).unwrap();
    trace(dir.path(), "orders.intent", "Ship/still_wanted");
    let replay = |env| {
        let (code, r) = intent(dir.path(), &["replay", "trace.json"], env);
        (code, r["replays"][0].clone())
    };

    // The rule needs a field the binding does not read.
    let blind = binding.replace(
        "[state.\"Shipment.parcels\"]\nread = \"{self}.parcels\"\n",
        "",
    );
    assert_ne!(blind, binding);
    std::fs::write(path("orders.intent.bind.toml"), blind).unwrap();
    let (code, r) = replay(Some("ORDERS_DEMO_BUGGY"));
    assert_eq!(
        (code, &r["verdict"]),
        (Some(2), &"unsupported".into()),
        "{r}"
    );
    assert!(
        r["reason"].as_str().unwrap().contains("shipment.parcels"),
        "{r}"
    );
    assert_eq!(r["unobserved"], serde_json::json!(["shipment.parcels"]));

    // The implementation fails in a way that is no rejection.
    let broken = binding.replace(
        "orders_demo.cancel({o}, {s})",
        "orders_demo.nothing({o}, {s})",
    );
    std::fs::write(path("orders.intent.bind.toml"), broken).unwrap();
    let (code, r) = replay(None);
    assert_eq!((code, &r["verdict"]), (Some(2), &"error".into()), "{r}");
    assert!(r["reason"].as_str().unwrap().contains("step 2"), "{r}");
    std::fs::write(path("orders.intent.bind.toml"), &binding).unwrap();

    // Nothing of the implementation ran yet.
    let unprepared = binding.replace("orders_demo.Order(", "orders_demo.Ordre(");
    assert_ne!(unprepared, binding);
    std::fs::write(path("orders.intent.bind.toml"), unprepared).unwrap();
    let (code, r) = replay(None);
    assert_eq!((code, &r["verdict"]), (Some(2), &"error".into()), "{r}");
    let reason = r["reason"].as_str().unwrap();
    assert!(reason.contains("could not be set up"), "{r}");
    std::fs::write(path("orders.intent.bind.toml"), &binding).unwrap();

    // The connection breaks along the way; only the implementation can do that.
    let config = std::fs::read_to_string(path("orders.intent.explore.toml")).unwrap();
    let config = config.replace("duplicates = 1", "disconnects = 1");
    std::fs::write(path("orders.intent.explore.toml"), &config).unwrap();
    let stale = intent(dir.path(), &["replay", "trace.json"], None);
    assert_eq!(stale.0, Some(2));
    assert!(
        stale.1["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("changed since"),
        "{}",
        stale.1
    );
    trace(dir.path(), "orders.intent", "Ship/still_wanted");
    let mut t: Value =
        serde_json::from_str(&std::fs::read_to_string(path("trace.json")).unwrap()).unwrap();
    let steps = t["counterexamples"][0]["steps"].as_array_mut().unwrap();
    for (at, kind) in [(2, "disconnect"), (3, "reconnect")] {
        let step = serde_json::json!({
            "n": 0, "kind": kind, "channel": "warehouse", "changes": [], "pending": [],
        });
        steps.insert(at, step);
    }
    for (n, s) in steps.iter_mut().enumerate() {
        s["n"] = (n + 1).into();
    }
    std::fs::write(path("trace.json"), t.to_string()).unwrap();
    let (code, r) = replay(Some("ORDERS_DEMO_BUGGY"));
    assert_eq!(
        (code, &r["verdict"]),
        (Some(2), &"unsupported".into()),
        "{r}"
    );
    assert!(
        r["reason"]
            .as_str()
            .unwrap()
            .contains("environment.disconnect"),
        "{r}"
    );

    let with = binding
        + "\n[environment]\ndisconnect = \"orders_demo.cut({channel})\"\n\
           reconnect = \"orders_demo.mend({channel})\"\n";
    std::fs::write(path("orders.intent.bind.toml"), with).unwrap();
    let mut demo = std::fs::read_to_string(path("orders_demo.py")).unwrap();
    demo += "\n\ndef cut(name):\n    assert name == \"warehouse\"\n\n\nmend = cut\n";
    std::fs::write(path("orders_demo.py"), demo).unwrap();
    let (code, r) = replay(Some("ORDERS_DEMO_BUGGY"));
    assert_eq!(
        (code, &r["verdict"]),
        (Some(1), &"reproduced".into()),
        "{r}"
    );
    assert_eq!(r["violated_at"], 5);
}

/// The bindings serve ordinary acceptance as well.
#[test]
fn the_examples_pass_acceptance() {
    if !python() {
        return;
    }
    for name in ["estop", "orders"] {
        let dir = scratch(name);
        let file = format!("{name}.intent");
        let (_, r) = intent(dir.path(), &["accept", "run", &file, "--out", "out"], None);
        assert_eq!(r["summary"]["failed"], 0, "{name}: {}", r["clauses"]);
        assert_eq!(r["gate"]["verdict"], "pass", "{name}: {}", r["clauses"]);
    }
}
