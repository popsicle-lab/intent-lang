//! Multi-file programs: `import` loading and directory-level checks.
//!
//! `fixtures/program/ok` splits one product over a concept module and three
//! rule files. Checked file by file, every intent looks unclaimed and the
//! `ProductStatus` lifecycle looks broken in each file; checked as a program,
//! the goal claims resolve and the lifecycle is whole. `fixtures/program/bad`
//! carries one of each program-level defect.

use std::path::Path;

use intent_lang_core::program::{
    check_program_level, discover, resolve_file, Loader, ResolvedFile,
};
use intent_lang_core::structure::{check_structure_with, StructureOptions};
use intent_lang_core::typeck::check_program_from;
use intent_lang_core::DiagLevel;

fn load(dir: &str) -> Vec<ResolvedFile> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/program")
        .join(dir);
    let mut loader = Loader::new();
    discover(&root)
        .unwrap()
        .iter()
        .map(|p| resolve_file(&mut loader, p).expect("fixture loads"))
        .collect()
}

fn program_codes(files: &[ResolvedFile], strict: bool) -> Vec<(String, DiagLevel)> {
    let (diags, _) = check_program_level(files, strict);
    diags
        .into_iter()
        .map(|d| (d.diagnostic.code, d.diagnostic.level))
        .collect()
}

#[test]
fn split_product_is_clean_as_a_program() {
    let files = load("ok");
    assert_eq!(files.len(), 4);
    for f in &files {
        assert!(
            f.diagnostics.is_empty(),
            "{}: {:?}",
            f.path.display(),
            f.diagnostics
        );
        let errors: Vec<_> = check_program_from(&f.program, f.imported_decls)
            .into_iter()
            .filter(|d| d.level == DiagLevel::Error)
            .collect();
        assert!(errors.is_empty(), "{}: {errors:?}", f.path.display());
    }
    assert_eq!(program_codes(&files, true), vec![]);
    let (_, summary) = check_program_level(&files, true);
    assert_eq!(
        summary.lifecycle.lifecycles,
        vec!["ProductStatus".to_string()]
    );
}

#[test]
fn file_by_file_the_same_product_looks_broken() {
    let files = load("ok");
    let release = files
        .iter()
        .find(|f| f.path.ends_with("release.intent"))
        .unwrap();

    // Judged from this file alone, the imported lifecycle has no creation
    // edge (CreateProduct lives in product.intent) and nothing claims the
    // intent (the goal lives in goals.intent).
    let naive = StructureOptions::file(false);
    let (diags, _) = check_structure_with(&release.program, naive);
    let codes: Vec<&str> = diags.iter().map(|d| d.code.as_str()).collect();
    assert!(codes.contains(&"S0001"), "{codes:?}");
    assert!(codes.contains(&"S0003"), "{codes:?}");

    // What `intent check <file>` runs: imported lifecycles are skipped.
    let scoped = StructureOptions {
        own_from: release.imported_decls,
        ..StructureOptions::file(false)
    };
    let (diags, _) = check_structure_with(&release.program, scoped);
    assert!(!diags.iter().any(|d| d.code == "S0003"), "{diags:?}");
}

#[test]
fn program_level_defects_are_reported() {
    let files = load("bad");
    let codes = program_codes(&files, false);
    assert!(
        codes.contains(&("E0014".into(), DiagLevel::Error)),
        "{codes:?}"
    );
    assert!(
        codes.contains(&("S0009".into(), DiagLevel::Warning)),
        "{codes:?}"
    );
    assert!(
        codes.contains(&("W0010".into(), DiagLevel::Warning)),
        "{codes:?}"
    );

    let strict = program_codes(&files, true);
    assert!(
        strict.contains(&("W0010".into(), DiagLevel::Error)),
        "{strict:?}"
    );
    assert!(
        strict.contains(&("S0009".into(), DiagLevel::Error)),
        "{strict:?}"
    );
}
