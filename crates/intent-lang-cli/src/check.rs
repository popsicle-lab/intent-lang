//! `intent check <file|dir>` — the `intent.check_report` artifact.
//!
//! A file is checked as one scope (its imports included). A directory is a
//! program: every `.intent` file under it is checked as its own scope, then
//! the cross-file checks run (goal claims, duplicate rule names, lifecycles
//! spread over several files). Both modes emit the same envelope.

use std::path::{Path, PathBuf};

use colored::Colorize;
use serde::Serialize;

use intent_lang_core::analysis::{intent_lifecycle, Lifecycle};
use intent_lang_core::program::{
    check_program_level, discover, line_col, resolve_file, LoadError, Loader, ProgramStructure,
    ResolvedFile,
};
use intent_lang_core::smt::{verify_vc, Counterexample, VerifyResult};
use intent_lang_core::structure::{check_structure_with, StructureOptions, StructureSummary};
use intent_lang_core::typeck::check_program_from;
use intent_lang_core::vcgen::{generate_vcs, VcKind};
use intent_lang_core::{DiagLevel, Diagnostic};
use intent_lang_syntax::ast::Declaration;

use crate::{display, tool_info, OutputFormat, ToolInfo};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Serialize)]
pub struct CheckReport {
    pub kind: &'static str,
    pub schema_version: u32,
    pub tool: ToolInfo,
    /// `file` or `program`
    pub mode: &'static str,
    pub root: String,
    pub strict: bool,
    pub include_asis: bool,
    pub files: Vec<FileReport>,
    /// Cross-file findings; present in `program` mode only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<ProgramReport>,
    pub summary: Summary,
    pub ok: bool,
}

#[derive(Serialize)]
pub struct FileReport {
    pub file: String,
    pub imports: Vec<ImportJson>,
    pub diagnostics: Vec<DiagJson>,
    pub results: Vec<ResultJson>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structure: Option<StructureSummary>,
    pub ok: bool,
}

#[derive(Serialize)]
pub struct ImportJson {
    pub path: String,
    pub alias: String,
    pub resolved: Option<String>,
}

#[derive(Serialize)]
pub struct ProgramReport {
    pub diagnostics: Vec<DiagJson>,
    pub structure: ProgramStructure,
}

#[derive(Serialize, Clone)]
pub struct DiagJson {
    /// `error` | `warning` | `info`
    pub level: String,
    pub code: String,
    pub message: String,
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub notes: Vec<String>,
}

#[derive(Serialize)]
pub struct ResultJson {
    pub name: String,
    /// `intent` | `theorem` | `example`
    pub kind: String,
    /// `verified` | `failed` | `unknown` | `error` | `self-contradictory` |
    /// `skipped` | `asis-skipped`
    pub status: String,
    pub detail: Option<String>,
    /// The model of a failed intent or theorem, one entry per state path;
    /// `null` for every other result.
    pub counterexample: Option<Counterexample>,
    /// `tobe` | `asis` | `current`
    pub lifecycle: String,
}

#[derive(Serialize, Default)]
pub struct Summary {
    pub files: usize,
    pub verified: usize,
    pub failed: usize,
    pub unknown: usize,
    pub error: usize,
    pub self_contradictory: usize,
    pub skipped: usize,
    pub asis_skipped: usize,
    /// Error-level diagnostics (files and program).
    pub errors: usize,
    pub warnings: usize,
}

pub struct CheckOptions {
    pub show_smt: bool,
    pub show_safety: bool,
    pub include_asis: bool,
    pub strict: bool,
    /// Project-defined annotation names (`--allow-annotation`).
    pub extra_annotations: Vec<String>,
}

fn level_str(l: DiagLevel) -> &'static str {
    match l {
        DiagLevel::Error => "error",
        DiagLevel::Warning => "warning",
        DiagLevel::Info => "info",
    }
}

fn diag_json(d: &Diagnostic, file: &Path, source: &str) -> DiagJson {
    let (line, col) = line_col(source, d.span.start);
    DiagJson {
        level: level_str(d.level).into(),
        code: d.code.clone(),
        message: d.message.clone(),
        file: display(file),
        line,
        col,
        notes: d.notes.clone(),
    }
}

fn lifecycle_str(l: Lifecycle) -> &'static str {
    match l {
        Lifecycle::AsIs => "asis",
        Lifecycle::ToBe => "tobe",
        Lifecycle::Current => "current",
    }
}

/// Load failure of a root file as a one-diagnostic file report.
fn failed_file(path: &Path, e: &LoadError) -> FileReport {
    let (code, message, line, col) = match e {
        LoadError::Io(m) => ("E0010".to_string(), m.clone(), 1, 1),
        LoadError::Parse { message, span } => {
            let source = std::fs::read_to_string(path).unwrap_or_default();
            let (l, c) = line_col(&source, span.start);
            ("PARSE".to_string(), message.clone(), l, c)
        }
    };
    FileReport {
        file: display(path),
        imports: vec![],
        diagnostics: vec![DiagJson {
            level: "error".into(),
            code,
            message,
            file: display(path),
            line,
            col,
            notes: vec![],
        }],
        results: vec![],
        structure: None,
        ok: false,
    }
}

/// Check one resolved file. `program_mode` leaves goal claims and lifecycles
/// to the program-level pass.
fn check_file(
    r: &ResolvedFile,
    opts: &CheckOptions,
    program_mode: bool,
    fmt: OutputFormat,
) -> FileReport {
    let mut report = FileReport {
        file: display(&r.path),
        imports: r
            .imports
            .iter()
            .map(|i| ImportJson {
                path: i.path.clone(),
                alias: i.alias.clone(),
                resolved: i.resolved.as_deref().map(display),
            })
            .collect(),
        diagnostics: vec![],
        results: vec![],
        structure: None,
        ok: true,
    };
    let prog = &r.program;
    let mut diags: Vec<Diagnostic> = r.diagnostics.clone();
    diags.extend(intent_lang_core::annotations::check_annotations(
        r.own_decls(),
        &opts.extra_annotations,
    ));
    if !program_mode {
        let (found, _) =
            intent_lang_core::product::check_product(&[r.own_decls()], false, opts.strict);
        diags.extend(found.into_iter().map(|(_, d)| d));
    }
    diags.extend(
        check_program_from(prog, r.imported_decls)
            .into_iter()
            // realized_by resolves across files in program mode.
            .filter(|d| !(program_mode && d.code == "W0010")),
    );
    let has_errors = diags.iter().any(|d| d.level == DiagLevel::Error);
    report.diagnostics = diags
        .iter()
        .map(|d| diag_json(d, &r.path, &r.source))
        .collect();
    if has_errors {
        report.ok = false;
        return report;
    }

    let (mut structure_diags, mut structure) = check_structure_with(
        prog,
        StructureOptions {
            strict: opts.strict,
            goal_claims: !program_mode,
            lifecycles: !program_mode,
            own_from: r.imported_decls,
        },
    );
    if !program_mode {
        for (_, span, c) in intent_lang_core::safety::check_safety(std::slice::from_ref(r)) {
            structure_diags.extend(c.diagnostic(&span, opts.strict));
            structure.safety_concerns.push(c);
        }
    }
    if structure_diags.iter().any(|d| d.level == DiagLevel::Error) {
        report.ok = false;
    }
    report.diagnostics.extend(
        structure_diags
            .iter()
            .map(|d| diag_json(d, &r.path, &r.source)),
    );
    report.structure = Some(structure);

    let lifecycles: std::collections::HashMap<String, Lifecycle> = prog
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Intent(i) => Some((i.name.clone(), intent_lifecycle(i))),
            _ => None,
        })
        .collect();

    for vc in generate_vcs(prog) {
        let kind = match vc.kind {
            VcKind::Intent => "intent",
            VcKind::Theorem => "theorem",
        };
        let lc = lifecycles
            .get(&vc.name)
            .copied()
            .unwrap_or(Lifecycle::Current);
        let push = |report: &mut FileReport,
                    status: &str,
                    detail: Option<String>,
                    counterexample: Option<Counterexample>| {
            report.results.push(ResultJson {
                name: vc.name.clone(),
                kind: kind.into(),
                status: status.into(),
                detail,
                counterexample,
                lifecycle: lifecycle_str(lc).into(),
            })
        };
        if lc == Lifecycle::AsIs && !opts.include_asis {
            push(&mut report, "asis-skipped", None, None);
            continue;
        }
        if matches!(fmt, OutputFormat::Text) && opts.show_safety && !vc.safety_rules.is_empty() {
            println!(
                "  {} applied safety rules for {}:",
                "ℹ️".blue(),
                vc.name.cyan()
            );
            for rule in &vc.safety_rules {
                println!("    - {}.invariant[{}]", rule.safety_name, rule.index);
            }
            println!();
        }
        if matches!(fmt, OutputFormat::Text) && opts.show_smt {
            let mut encoder = intent_lang_core::smt::SmtEncoder::new(prog);
            encoder.encode_vc(&vc, prog);
            println!(
                "  {} SMT for {}:\n{}\n",
                "🔍".blue(),
                vc.name.cyan(),
                encoder.get_output()
            );
        }
        if let Some(reason) = &vc.unsupported {
            // A skipped theorem is not proved; `--strict` must not pass it.
            if opts.strict {
                report.ok = false;
            }
            push(&mut report, "skipped", Some(reason.clone()), None);
            continue;
        }
        let (status, detail, counterexample) = match verify_vc(&vc, prog) {
            VerifyResult::Verified => ("verified", None, None),
            VerifyResult::Failed { counterexample } => (
                "failed",
                Some(counterexample.to_string()),
                Some(counterexample),
            ),
            VerifyResult::Unknown { reason } => ("unknown", Some(reason), None),
            VerifyResult::Error { message } => ("error", Some(message), None),
            VerifyResult::SelfContradictory => (
                "self-contradictory",
                Some(
                    "V0020: clauses are unsatisfiable — no state can ever satisfy this intent \
                     (vacuous verification rejected)"
                        .to_string(),
                ),
                None,
            ),
        };
        if status != "verified" {
            report.ok = false;
        }
        push(&mut report, status, detail, counterexample);
    }

    for er in intent_lang_core::example::check_examples(prog) {
        use intent_lang_core::example::ExampleStatus;
        let (status, detail) = match &er.status {
            ExampleStatus::Consistent => ("verified", None),
            ExampleStatus::Violates { clause_id, clause } => (
                "failed",
                Some(format!("V0021: example contradicts {clause_id}: {clause}")),
            ),
            ExampleStatus::ViolatesFrame { clause_id, field } => (
                "failed",
                Some(format!(
                    "V0021: example contradicts {clause_id}: `{field}` changes but is outside the intent's frame (not in `modifies`)"
                )),
            ),
            ExampleStatus::Inconsistent => (
                "failed",
                Some("V0021: example inconsistent with full clause set".to_string()),
            ),
            ExampleStatus::Unknown { reason } => ("unknown", Some(reason.clone())),
        };
        if status != "verified" {
            report.ok = false;
        }
        let name = match &er.title {
            Some(t) => format!("{} \"{t}\"", er.intent),
            None => er.intent.clone(),
        };
        report.results.push(ResultJson {
            name,
            kind: "example".into(),
            status: status.into(),
            detail,
            counterexample: None,
            lifecycle: "current".into(),
        });
    }
    report
}

fn summarize(files: &[FileReport], program: Option<&ProgramReport>) -> Summary {
    let mut s = Summary {
        files: files.len(),
        ..Default::default()
    };
    for f in files {
        for r in &f.results {
            match r.status.as_str() {
                "verified" => s.verified += 1,
                "failed" => s.failed += 1,
                "unknown" => s.unknown += 1,
                "error" => s.error += 1,
                "self-contradictory" => s.self_contradictory += 1,
                "skipped" => s.skipped += 1,
                "asis-skipped" => s.asis_skipped += 1,
                _ => {}
            }
        }
    }
    let all = files
        .iter()
        .flat_map(|f| f.diagnostics.iter())
        .chain(program.into_iter().flat_map(|p| p.diagnostics.iter()));
    for d in all {
        match d.level.as_str() {
            "error" => s.errors += 1,
            "warning" => s.warnings += 1,
            _ => {}
        }
    }
    s
}

pub fn run(path: &Path, opts: CheckOptions, fmt: OutputFormat) -> bool {
    let mut loader = Loader::new();
    let program_mode = path.is_dir();
    let roots: Vec<PathBuf> = if program_mode {
        match discover(path) {
            Ok(v) => v,
            Err(e) => {
                eprintln!(
                    "{} cannot read {}: {e}",
                    "error:".red().bold(),
                    path.display()
                );
                std::process::exit(2);
            }
        }
    } else {
        vec![path.to_path_buf()]
    };

    let mut files = Vec::new();
    let mut resolved = Vec::new();
    for root in &roots {
        if matches!(fmt, OutputFormat::Text) {
            println!("\n  {} {}...\n", "Checking".bold(), display(root).cyan());
        }
        let report = match resolve_file(&mut loader, root) {
            Err(e) => failed_file(root, &e),
            Ok(r) => {
                let rep = check_file(&r, &opts, program_mode, fmt);
                resolved.push(r);
                rep
            }
        };
        if matches!(fmt, OutputFormat::Text) {
            print_file(&report);
        }
        files.push(report);
    }

    let program = program_mode.then(|| {
        let (diags, structure) = check_program_level(&resolved, opts.strict);
        let sources: std::collections::HashMap<&Path, &str> = resolved
            .iter()
            .map(|r| (r.path.as_path(), r.source.as_str()))
            .collect();
        ProgramReport {
            diagnostics: diags
                .iter()
                .map(|d| {
                    diag_json(
                        &d.diagnostic,
                        &d.file,
                        sources.get(d.file.as_path()).copied().unwrap_or(""),
                    )
                })
                .collect(),
            structure,
        }
    });
    if let (Some(p), OutputFormat::Text) = (&program, fmt) {
        println!("\n  {} {}\n", "Program".bold(), display(path).cyan());
        for d in &p.diagnostics {
            print_diag(d);
        }
    }

    let summary = summarize(&files, program.as_ref());
    let ok = files.iter().all(|f| f.ok)
        && program
            .as_ref()
            .is_none_or(|p| p.diagnostics.iter().all(|d| d.level != "error"));

    match fmt {
        OutputFormat::Json => {
            let report = CheckReport {
                kind: "intent.check_report",
                schema_version: SCHEMA_VERSION,
                tool: tool_info(),
                mode: if program_mode { "program" } else { "file" },
                root: display(path),
                strict: opts.strict,
                include_asis: opts.include_asis,
                files,
                program,
                summary,
                ok,
            };
            println!("{}", serde_json::to_string_pretty(&report).unwrap());
        }
        OutputFormat::Text => {
            println!(
                "  {} {} file(s): {} verified, {} failed, {} unknown, {} error, {} self-contradictory, {} skipped, {} asis-skipped; {} error diagnostic(s), {} warning(s)\n",
                // Passing with skipped theorems is not a full pass: they were
                // never proved.
                match (ok, summary.skipped) {
                    (false, _) => "❌".red(),
                    (true, 0) => "✅".green(),
                    (true, _) => "⚠️".yellow(),
                },
                summary.files,
                summary.verified,
                summary.failed,
                summary.unknown,
                summary.error,
                summary.self_contradictory,
                summary.skipped,
                summary.asis_skipped,
                summary.errors,
                summary.warnings
            );
        }
    }
    ok
}

fn print_diag(d: &DiagJson) {
    let (icon, label) = match d.level.as_str() {
        "error" => ("❌".red().to_string(), "error".red().bold().to_string()),
        "warning" => (
            "⚠️".yellow().to_string(),
            "warning".yellow().bold().to_string(),
        ),
        _ => ("ℹ️".blue().to_string(), "info".blue().bold().to_string()),
    };
    eprintln!(
        "  {} {}[{}]: {}\n    --> {}:{}:{}",
        icon, label, d.code, d.message, d.file, d.line, d.col
    );
    for note in &d.notes {
        eprintln!("    {} {note}", "=".dimmed());
    }
    eprintln!();
}

fn print_file(f: &FileReport) {
    for d in &f.diagnostics {
        print_diag(d);
    }
    for r in &f.results {
        let name = r.name.as_str();
        match r.status.as_str() {
            "verified" => println!(
                "  {} {} {} — {}",
                "✅".green(),
                r.kind,
                name.green().bold(),
                "verified".green()
            ),
            "asis-skipped" => println!(
                "  {} {} {} — {} (legacy track; pass --include-asis to verify)",
                "🟡".yellow(),
                r.kind,
                name.yellow().bold(),
                "skipped".yellow()
            ),
            "skipped" | "unknown" => println!(
                "  {} {} {} — {} ({})",
                "⚠️".yellow(),
                r.kind,
                name.yellow().bold(),
                r.status.yellow(),
                r.detail
                    .as_deref()
                    .unwrap_or("")
                    .lines()
                    .next()
                    .unwrap_or("")
            ),
            other => {
                println!(
                    "  {} {} {} — {}",
                    "❌".red(),
                    r.kind,
                    name.red().bold(),
                    other.to_uppercase().red().bold()
                );
                if let Some(detail) = &r.detail {
                    for line in detail.lines().take(20) {
                        println!("       {line}");
                    }
                    println!();
                }
            }
        }
    }
}
