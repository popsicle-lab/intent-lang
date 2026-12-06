//! Generated code of each adapter for a binding with a `[fixture]`, compared
//! with reviewed files under `tests/golden/`. A mismatch writes the actual
//! output to `target/golden/<name>` for review.

use std::path::{Path, PathBuf};

use intent_lang_accept::binding::load_binding;
use intent_lang_accept::codegen::{generate, GenRequest};

const INTENT: &str = "../../examples/acceptance/transfer.intent";

fn generated(name: &str) -> String {
    let binding_file = PathBuf::from(format!("tests/golden/{name}.bind.toml"));
    let binding = load_binding(&binding_file).unwrap();
    let prog = intent_lang_syntax::parse(&std::fs::read_to_string(INTENT).unwrap()).unwrap();
    let gen = generate(&GenRequest {
        prog: &prog,
        binding: &binding,
        intent_file: Path::new(INTENT),
        binding_file: &binding_file,
        out_dir: Path::new("intent-accept"),
    })
    .unwrap();
    // sys.path entries are absolute; keep the golden file machine-independent.
    let mut code = gen.test_code;
    for dir in [
        binding_file.parent().unwrap(),
        Path::new(INTENT).parent().unwrap(),
    ] {
        let abs = dir.canonicalize().unwrap();
        code = code.replace(&format!("{:?}", abs.to_string_lossy()), "\"<dir>\"");
    }
    code
}

#[test]
fn fixture_bindings_generate_the_reviewed_code() {
    let mut mismatches = Vec::new();
    for (name, ext) in [
        ("python-fixture", "py"),
        ("go-fixture", "go"),
        ("rust-fixture", "rs"),
    ] {
        let actual = generated(name);
        let golden = PathBuf::from(format!("tests/golden/{name}.{ext}.txt"));
        let expected = std::fs::read_to_string(&golden).unwrap_or_default();
        if actual != expected {
            let out = Path::new("../../target/golden").join(format!("{name}.{ext}.txt"));
            std::fs::create_dir_all(out.parent().unwrap()).unwrap();
            std::fs::write(&out, &actual).unwrap();
            mismatches.push(format!(
                "{} differs from {}",
                golden.display(),
                out.display()
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
