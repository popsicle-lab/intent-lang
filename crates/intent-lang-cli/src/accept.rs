//! `intent accept check | gen | run` (RFC: executable-acceptance).
//!
//! Exit codes: 0 gate passed, 1 gate failed (or binding check errors for
//! `check`), 2 the run could not produce a trustworthy result (requirements
//! do not typecheck, invalid binding or coverage, runner failure).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process;

use colored::Colorize;
use intent_lang_accept::binding::{load_binding, Binding};
use intent_lang_accept::check::{check_binding, BindingCheck, Finding};
use intent_lang_accept::codegen::{generate, slug, BranchReach, GenRequest, Manifest};
use intent_lang_accept::coverage::{check_coverage, load_coverage, ExternalCoverage};
use intent_lang_accept::report::{
    build_report, BindingRun, BranchStatus, ClauseStatus, Expect, GateMode, Verdict,
};
use intent_lang_core::typeck::check_program;
use intent_lang_core::DiagLevel;
use intent_lang_syntax::ast::Program;

use crate::{artifact, display, error_artifact, fail, json_mode, parse_or_die, OutputFormat};

/// No trustworthy result: exit 2, with an `intent.error` on stdout in JSON
/// mode.
fn die(file: &Path, message: impl std::fmt::Display) -> ! {
    eprintln!("  {} {message}", "❌".red());
    if json_mode() {
        println!(
            "{}",
            error_artifact(file, "ACCEPT", &message.to_string(), 1, 1)
        );
    }
    process::exit(2);
}

/// `<file>.bind.toml`, the binding used when no `--binding` is given.
pub(crate) fn default_binding(file: &Path) -> PathBuf {
    let mut p = file.to_path_buf();
    let name = p
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    p.set_file_name(format!("{name}.bind.toml"));
    p
}

fn bindings_or_default(file: &Path, bindings: Vec<PathBuf>) -> Vec<PathBuf> {
    if bindings.is_empty() {
        vec![default_binding(file)]
    } else {
        bindings
    }
}

fn print_findings(findings: &[Finding]) {
    for f in findings {
        let icon = if f.level == "error" {
            "❌".red()
        } else {
            "⚠️".yellow()
        };
        eprintln!(
            "  {icon} {}[{}] {}: {}",
            f.level, f.code, f.entry, f.message
        );
    }
}

/// Parse and typecheck; errors are fatal — goal A gates goal B.
fn requirements(file: &PathBuf) -> Program {
    let prog = parse_or_die(file);
    let errors: Vec<_> = check_program(&prog)
        .into_iter()
        .filter(|d| d.level == DiagLevel::Error)
        .collect();
    if !errors.is_empty() {
        for d in &errors {
            eprintln!("  {} {d}", "❌".red());
        }
        die(
            file,
            "requirements must typecheck before acceptance (goal A gates goal B)",
        );
    }
    prog
}

/// Load external coverage; dangling clause tags are fatal like binding
/// errors.
fn coverage(prog: &Program, file: &Path, files: &[PathBuf]) -> Vec<ExternalCoverage> {
    let loaded: Vec<ExternalCoverage> = files
        .iter()
        .map(|f| load_coverage(f).unwrap_or_else(|e| die(f, e)))
        .collect();
    let findings: Vec<Finding> = loaded
        .iter()
        .flat_map(|c| check_coverage(prog, c))
        .collect();
    if !findings.is_empty() {
        print_findings(&findings);
        die(file, "coverage tags name clauses the requirements do not have (see `intent accept check --coverage`)");
    }
    loaded
}

/// Check one binding, generate its tests and manifest and write them; the
/// manifest goes to the returned `<out>/<binding name>/`.
fn generate_one(
    prog: &Program,
    file: &Path,
    binding_path: &Path,
    binding: &Binding,
    out: &Path,
) -> (Manifest, PathBuf) {
    let check = check_binding(prog, binding, false);
    print_findings(&check.findings);
    if !check.ok {
        die(
            file,
            format!(
                "the binding {} does not match the requirements (see `intent accept check`)",
                binding_path.display()
            ),
        );
    }
    let out_dir = out.join(slug(&binding.name(binding_path)));
    let gen = generate(&GenRequest {
        prog,
        binding,
        intent_file: file,
        binding_file: binding_path,
        out_dir: &out_dir,
    })
    .unwrap_or_else(|e| die(file, e));
    for dir in [Some(out_dir.as_path()), gen.test_path.parent()]
        .into_iter()
        .flatten()
    {
        std::fs::create_dir_all(dir)
            .unwrap_or_else(|e| die(file, format!("cannot create {}: {e}", dir.display())));
    }
    let write = |path: &Path, text: &str| {
        std::fs::write(path, text)
            .unwrap_or_else(|e| die(file, format!("cannot write {}: {e}", path.display())));
    };
    write(&gen.test_path, &gen.test_code);
    write(
        &out_dir.join("acceptance_manifest.json"),
        &artifact(
            "intent.acceptance_manifest",
            serde_json::json!({}),
            &gen.manifest,
        ),
    );
    (gen.manifest, out_dir)
}

fn generate_all(
    prog: &Program,
    file: &Path,
    bindings: &[PathBuf],
    out: &Path,
) -> Vec<(Manifest, PathBuf)> {
    let loaded: Vec<(&PathBuf, Binding)> = bindings
        .iter()
        .map(|b| (b, load_binding(b).unwrap_or_else(|e| die(b, e))))
        .collect();
    let mut names = BTreeSet::new();
    for (path, b) in &loaded {
        let name = slug(&b.name(path));
        if !names.insert(name) {
            die(
                file,
                format!(
                    "two bindings share the name `{}`; set a distinct `meta.name` in each",
                    b.name(path)
                ),
            );
        }
    }
    loaded
        .iter()
        .map(|(path, b)| generate_one(prog, file, path, b, out))
        .collect()
}

pub(crate) fn check(
    file: &PathBuf,
    binding: Option<PathBuf>,
    coverage_files: &[PathBuf],
    strict: bool,
    fmt: OutputFormat,
) {
    let binding_path = binding.unwrap_or_else(|| default_binding(file));
    let prog = parse_or_die(file);
    let binding = match load_binding(&binding_path) {
        Ok(b) => b,
        Err(e) => {
            if matches!(fmt, OutputFormat::Json) {
                fail(&binding_path, "BINDING", e.to_string(), 1, 1);
            }
            die(&binding_path, e)
        }
    };
    let mut extra = Vec::new();
    for f in coverage_files {
        match load_coverage(f) {
            Ok(c) => extra.extend(check_coverage(&prog, &c)),
            Err(e) if matches!(fmt, OutputFormat::Json) => fail(f, "COVERAGE", e.to_string(), 1, 1),
            Err(e) => die(f, e),
        }
    }
    let report: BindingCheck = check_binding(&prog, &binding, strict).with_findings(extra);
    match fmt {
        OutputFormat::Json => println!(
            "{}",
            artifact(
                "intent.binding_check",
                serde_json::json!({ "file": display(file), "binding": display(&binding_path), "strict": strict }),
                &report,
            )
        ),
        OutputFormat::Text => {
            println!(
                "\n  {} {} ↔ {}\n",
                "Binding check".bold(),
                file.display(),
                binding_path.display().to_string().cyan()
            );
            for f in &report.findings {
                let icon = if f.level == "error" {
                    "❌".red()
                } else {
                    "⚠️".yellow()
                };
                println!(
                    "  {icon} {}[{}] {}: {}",
                    f.level,
                    f.code,
                    f.entry.bold(),
                    f.message
                );
            }
            let s = &report.summary;
            println!(
                "\n  {} {} op(s) bound, {} manual, {} unbound intent(s), {} dead entr(ies); {} error(s), {} warning(s)\n",
                if report.ok { "✅".green() } else { "❌".red() },
                s.ops_bound, s.manual, s.unbound_intents.len(), s.dead_entries, s.errors, s.warnings
            );
        }
    }
    if !report.ok {
        process::exit(1);
    }
}

pub(crate) fn gen(file: &PathBuf, bindings: Vec<PathBuf>, out: &Path) {
    let prog = requirements(file);
    let bindings = bindings_or_default(file, bindings);
    for (m, dir) in generate_all(&prog, file, &bindings, out) {
        println!(
            "\n  {} {} — {} test(s), {} machine clause(s), {} manual item(s)",
            "Generated".bold(),
            m.binding_name.cyan(),
            m.tests.len().to_string().cyan(),
            m.machine_clause_ids.len().to_string().cyan(),
            m.manual_items.len().to_string().yellow()
        );
        println!("    tests:    {}", m.test_file);
        println!(
            "    manifest: {}",
            dir.join("acceptance_manifest.json").display()
        );
        if !m.manual_items.is_empty() {
            println!(
                "\n  {}",
                "Manual checklist (D7 — never silently skipped):"
                    .yellow()
                    .bold()
            );
            for item in &m.manual_items {
                println!("    • {} — {}", item.clause_id.yellow(), item.reason);
            }
        }
        let unmet: Vec<_> = m
            .conditions
            .iter()
            .flat_map(|c| c.branches.iter().map(move |b| (&c.clause_id, b)))
            .filter(|(_, b)| b.tests_apart.is_empty())
            .collect();
        if !unmet.is_empty() {
            println!(
                "\n  {}",
                "Conditions no generated test makes hold:".yellow().bold()
            );
            for (id, b) in unmet {
                let why = match (b.reach, &b.reason) {
                    (BranchReach::Reachable, _) | (_, None) => "no test could be generated",
                    (_, Some(r)) => r,
                };
                println!("    • {} when {} — {why}", id.yellow(), b.condition);
            }
        }
    }
    println!();
}

pub(crate) struct RunArgs {
    pub bindings: Vec<PathBuf>,
    pub coverage: Vec<PathBuf>,
    pub out: PathBuf,
    pub gate: GateMode,
    pub expect: Expect,
}

pub(crate) fn run(file: &PathBuf, args: RunArgs, fmt: OutputFormat) {
    let report_path = args.out.join("acceptance_report.json");
    // A report of an earlier run must not pass for the result of this one
    // when it stops halfway; there may be none.
    let _ = std::fs::remove_file(&report_path);
    let prog = requirements(file);
    let external = coverage(&prog, file, &args.coverage);
    let bindings = bindings_or_default(file, args.bindings);
    let generated = generate_all(&prog, file, &bindings, &args.out);
    let results: Vec<_> = generated
        .iter()
        .map(|(m, dir)| {
            intent_lang_accept::adapter::run_tests(m, dir).unwrap_or_else(|e| die(file, e))
        })
        .collect();
    let runs: Vec<BindingRun> = generated
        .iter()
        .zip(&results)
        .map(|((manifest, _), results)| BindingRun { manifest, results })
        .collect();
    let report = build_report(&display(file), &runs, &external, args.gate, args.expect);

    let json = artifact("intent.acceptance_report", serde_json::json!({}), &report);
    std::fs::write(&report_path, &json)
        .unwrap_or_else(|e| die(file, format!("cannot write {}: {e}", report_path.display())));

    match fmt {
        OutputFormat::Json => println!("{json}"),
        OutputFormat::Text => {
            let names: Vec<String> = report
                .sources
                .iter()
                .map(|s| match s {
                    intent_lang_accept::report::SourceInfo::Binding { name, adapter, .. } => {
                        format!("{name} ({adapter})")
                    }
                    intent_lang_accept::report::SourceInfo::External { name, .. } => {
                        format!("{name} (external)")
                    }
                })
                .collect();
            println!(
                "\n  {} {} — {}\n",
                "Acceptance".bold(),
                report.file.cyan(),
                names.join(", ")
            );
            let multi = report.sources.len() > 1;
            for c in &report.clauses {
                let via = if multi {
                    let s: Vec<&str> = c
                        .sources
                        .iter()
                        .filter(|s| s.status == c.status)
                        .map(|s| s.source.as_str())
                        .collect();
                    format!(" via {}", s.join(", "))
                } else {
                    String::new()
                };
                match c.status {
                    ClauseStatus::Passed => println!(
                        "  {} {} — passed ({} scenario(s)){via}",
                        "✅".green(),
                        c.id.green(),
                        c.scenarios
                    ),
                    ClauseStatus::Failed => {
                        println!(
                            "  {} {} — {}{via}",
                            "❌".red(),
                            c.id.red().bold(),
                            "FAILED".red().bold()
                        );
                        if let Some(d) = &c.detail {
                            println!("       {d}");
                        }
                        if let Some(s) = &c.scenario {
                            println!("       scenario: {s}");
                        }
                        if let Some(r) = &c.reason {
                            println!("       {r}");
                        }
                    }
                    ClauseStatus::Unexercised => println!(
                        "  {} {} — unexercised ({}){via}",
                        "⚠️".yellow(),
                        c.id.yellow(),
                        c.reason.as_deref().unwrap_or("")
                    ),
                    ClauseStatus::Blocked => {
                        println!(
                            "  {} {} — blocked ({}){via}",
                            "⚠️".yellow(),
                            c.id.yellow(),
                            c.reason.as_deref().unwrap_or("")
                        );
                        if let Some(f) = &c.failure {
                            let at = f.location.iter().map(|l| format!(" [{l}]"));
                            println!("       {}{}", f.message, at.collect::<String>());
                        }
                    }
                    ClauseStatus::Skipped => {
                        println!("  {} {} — skipped{via}", "⚠️".yellow(), c.id.yellow())
                    }
                    ClauseStatus::ManualPending => println!(
                        "  {} {} — manual-pending ({}){via}",
                        "🟡".yellow(),
                        c.id.yellow(),
                        c.reason.as_deref().unwrap_or("")
                    ),
                }
                for b in c.condition.iter().flat_map(|k| &k.branches) {
                    let status = match b.status {
                        BranchStatus::Exercised => continue,
                        BranchStatus::Unexercised => "never held on its own",
                        BranchStatus::Unreachable => "can never hold",
                        BranchStatus::Contradictory => "contradicts the other clauses",
                        BranchStatus::Undetermined => "not known whether it held",
                    };
                    println!("       {} {}: {status}", "when".dimmed(), b.condition);
                }
            }
            if !report.goals.is_empty() {
                println!("\n  {}", "Goals:".bold());
                for g in &report.goals {
                    println!(
                        "    • {} — machine {}/{} passed, {} manual pending",
                        g.name.cyan(),
                        g.machine.passed,
                        g.machine.total,
                        g.manual.pending
                    );
                }
            }
            let s = &report.summary;
            let verdict = report.gate.verdict.as_str();
            println!(
                "\n  {} {} passed · {} failed · {} unexercised · {} blocked · {} skipped · {} manual-pending · gate[{}] = {}\n",
                "Summary:".bold(),
                s.passed.to_string().green(),
                s.failed.to_string().red(),
                s.unexercised.to_string().yellow(),
                s.blocked,
                s.skipped,
                s.manual_pending.to_string().yellow(),
                report.gate.mode.as_str(),
                if report.gate.verdict == Verdict::Fail {
                    verdict.red().bold().to_string()
                } else {
                    verdict.green().bold().to_string()
                }
            );
            if report.gate.expect == Expect::Fail {
                println!(
                    "  {} expect fail: {} generated test(s) ran, {} passed, {} broke without seeing a clause violated{}",
                    "Red step:".bold(),
                    s.tests_run,
                    report.gate.unexpected_passes.len(),
                    s.tests_errored,
                    if s.tests_run == 0 {
                        " — nothing was shown to fail"
                    } else {
                        ""
                    }
                );
                for t in &report.gate.unexpected_passes {
                    println!("    • {} passed before the implementation", t.yellow());
                }
                println!();
            }
            println!("    report: {}\n", report_path.display());
        }
    }
    if report.gate.verdict == Verdict::Fail {
        process::exit(1);
    }
}
