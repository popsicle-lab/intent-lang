//! The samples under `docs/protocol/samples` are real output of the commands
//! `cases.json` lists. This test runs every command again and compares.
//!
//! `INTENT_UPDATE_SAMPLES=1 cargo test -p intent-lang-cli --test samples`
//! writes the current output instead; review it before committing.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const SAMPLES: &str = "docs/protocol/samples";

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn pytest_available() -> bool {
    let ok = Command::new("python3")
        .args(["-m", "pytest", "--version"])
        .output()
        .is_ok_and(|o| o.status.success());
    assert!(
        ok || std::env::var_os("INTENT_REQUIRE_PYTEST").is_none(),
        "INTENT_REQUIRE_PYTEST is set but python3 -m pytest is unavailable"
    );
    ok
}

/// The producer changes with every commit; it is recorded, not compared.
fn without_tool(mut v: Value) -> Value {
    v.as_object_mut().unwrap().remove("tool");
    v
}

#[test]
fn samples_are_what_the_commands_print() {
    let update = std::env::var_os("INTENT_UPDATE_SAMPLES").is_some();
    let dir = root().join(SAMPLES);
    let index: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    let readme = std::fs::read_to_string(dir.join("README.md")).unwrap();
    let pytest = pytest_available();
    let mut stale = Vec::new();
    for case in index["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let args: Vec<&str> = case["args"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a.as_str().unwrap())
            .collect();
        if ["accept", "replay"].contains(&args[0]) && !pytest {
            eprintln!("skipping {name}: python3/pytest not available");
            continue;
        }
        let out = tempfile::tempdir().unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_intent"));
        cmd.current_dir(root())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .args(["--format", "json"])
            .args(args.iter().map(|a| match *a {
                "{out}" => out.path().to_str().unwrap(),
                a => a,
            }));
        for (k, v) in case["env"].as_object().into_iter().flatten() {
            cmd.env(k, v.as_str().unwrap());
        }
        let run = cmd.output().unwrap();
        let printed = String::from_utf8(run.stdout).unwrap();
        let actual: Value = serde_json::from_str(&printed).unwrap_or_else(|e| {
            panic!(
                "{name}: {e}\n{printed}\n{}",
                String::from_utf8_lossy(&run.stderr)
            )
        });
        assert_eq!(
            run.status.code().map(i64::from),
            case["exit"].as_i64(),
            "{name}: exit code"
        );
        assert!(
            readme.contains(&format!("`{name}`")),
            "{name} is not in README.md"
        );
        let file = dir.join("output").join(format!("{name}.json"));
        let expected = std::fs::read_to_string(&file)
            .ok()
            .map(|t| serde_json::from_str(&t).unwrap());
        if expected.map(without_tool) == Some(without_tool(actual)) {
            continue;
        }
        if update {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, printed).unwrap();
        } else {
            stale.push(name.to_string());
        }
    }
    assert!(
        stale.is_empty(),
        "samples differ from the current output (INTENT_UPDATE_SAMPLES=1 rewrites them): {stale:?}"
    );
}
