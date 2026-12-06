mod check;
mod facts;
mod symbols;

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use serde::Serialize;

use intent_lang_core::analysis::{
    coverage_report, diff as ana_diff, explain as ana_explain, impact as ana_impact,
    testspec as ana_testspec, Change, Lifecycle, ModificationKind,
};
use intent_lang_core::typeck::check_program;
use intent_lang_core::DiagLevel;
use intent_lang_syntax::parse;

#[derive(Parser)]
#[command(
    name = "intent",
    version = VERSION,
    about = "intent-lang: requirements modeling DSL with formal verification"
)]
struct Cli {
    /// Output format (applies to all subcommands)
    #[arg(long, value_enum, default_value_t = OutputFormat::Text, global = true)]
    format: OutputFormat,

    /// Project-defined annotation name accepted without a W0013 warning
    /// (repeatable)
    #[arg(long = "allow-annotation", value_name = "NAME", global = true)]
    allow_annotation: Vec<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum OutputFormat {
    Text,
    Json,
}

#[derive(Subcommand)]
enum Commands {
    /// Parse, type-check, and verify an .intent file, or every .intent file
    /// under a directory as one program (imports loaded, goals resolved
    /// across files)
    Check {
        /// A `.intent` file, or a directory checked as one program
        file: PathBuf,
        /// Show SMT-LIB2 encoding (debug)
        #[arg(long)]
        show_smt: bool,
        /// Show applied safety rules
        #[arg(long)]
        show_safety: bool,
        /// Include @asis intents (default: skip them)
        #[arg(long)]
        include_asis: bool,
        /// Treat ambiguous structural findings (unclaimed goals, missing
        /// creation edge / terminal state, missing examples) as errors.
        /// Off by default because the tool cannot tell those apart from
        /// legitimate modeling choices; skills turn it on.
        #[arg(long)]
        strict: bool,
    },
    /// Parse and dump AST (debug)
    Parse { file: PathBuf },
    /// List the declarations of a file, or of every file under a directory,
    /// with imports resolved (`intent.symbols`; JSON only)
    Symbols { path: PathBuf },
    /// Run completeness analysis on `coverage` blocks
    Coverage { file: PathBuf },
    /// Emit a test specification (scenarios per intent) — for downstream tools
    Testspec { file: PathBuf },
    /// Diff two .intent files; classify changes (loosened / tightened / reshaped)
    Diff { old: PathBuf, new: PathBuf },
    /// Walk diff to identify affected goals and coverage scenarios
    Impact { old: PathBuf, new: PathBuf },
    /// Render a plain-English explanation of an intent / safety / goal
    Explain { file: PathBuf, target: String },
    /// Audit a .intent against the facts.md it was translated from:
    /// which confirmed facts never became a clause, and which referenced
    /// fact_ids are dangling or unconfirmed
    Trace {
        file: PathBuf,
        /// Facts document (defaults to <domain>.facts.md next to the .intent)
        #[arg(long)]
        facts: Option<PathBuf>,
    },
    /// Executable acceptance pipeline (RFC: executable-acceptance)
    Accept {
        #[command(subcommand)]
        command: AcceptCommands,
    },
}

#[derive(Subcommand)]
enum AcceptCommands {
    /// Validate a binding against the requirements without generating or
    /// running anything: dead entries, unknown placeholders, unbound intents
    Check {
        file: PathBuf,
        /// Binding file (defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Option<PathBuf>,
        /// Intents with neither an `ops` nor a `manual` entry are errors
        #[arg(long)]
        strict: bool,
    },
    /// Generate pytest file + manifest from .intent + binding (deterministic)
    Gen {
        file: PathBuf,
        /// Binding file (defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Option<PathBuf>,
        /// Output directory for generated tests
        #[arg(long, default_value = "intent-accept")]
        out: PathBuf,
    },
    /// gen + run pytest + merge results into intent.acceptance_report
    Run {
        file: PathBuf,
        /// Binding file (defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Option<PathBuf>,
        /// Output directory for generated tests and report
        #[arg(long, default_value = "intent-accept")]
        out: PathBuf,
        /// Gate mode: strict (manual-pending fails too) or lenient
        #[arg(long, value_enum, default_value_t = GateModeArg::Strict)]
        gate: GateModeArg,
    },
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum GateModeArg {
    Strict,
    Lenient,
}

/// `0.3.0 (4f0b780)` — the commit tells a release build from a build of main.
const VERSION: &str = match option_env!("INTENT_GIT_COMMIT") {
    Some(_) => concat!(
        env!("CARGO_PKG_VERSION"),
        " (",
        env!("INTENT_GIT_COMMIT"),
        ")"
    ),
    None => env!("CARGO_PKG_VERSION"),
};

/// Producer of an artifact.
#[derive(Serialize, Clone)]
pub struct ToolInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub commit: Option<&'static str>,
}

pub fn tool_info() -> ToolInfo {
    ToolInfo {
        name: "intent",
        version: env!("CARGO_PKG_VERSION"),
        commit: option_env!("INTENT_GIT_COMMIT"),
    }
}

pub(crate) fn display(p: &std::path::Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

static FORMAT: std::sync::OnceLock<OutputFormat> = std::sync::OnceLock::new();

/// Serialize an artifact: `kind`, `schema_version` and `tool` first, then
/// `head` (e.g. `file`), then the body's own fields.
pub(crate) fn artifact<T: Serialize>(kind: &str, head: serde_json::Value, body: &T) -> String {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), kind.into());
    out.insert("schema_version".into(), check::SCHEMA_VERSION.into());
    out.insert("tool".into(), serde_json::to_value(tool_info()).unwrap());
    if let serde_json::Value::Object(h) = head {
        out.extend(h);
    }
    if let serde_json::Value::Object(b) = serde_json::to_value(body).unwrap() {
        for (k, v) in b {
            if k != "kind" {
                out.insert(k, v);
            }
        }
    }
    serde_json::to_string_pretty(&serde_json::Value::Object(out)).unwrap()
}

/// In JSON mode, failures are an `intent.error` artifact on stdout.
fn fail(file: &std::path::Path, code: &str, message: String, line: usize, col: usize) -> ! {
    if matches!(FORMAT.get(), Some(OutputFormat::Json)) {
        println!(
            "{}",
            artifact(
                "intent.error",
                serde_json::json!({ "file": display(file) }),
                &serde_json::json!({
                    "diagnostics": [{
                        "level": "error", "code": code, "message": message,
                        "file": display(file), "line": line, "col": col, "notes": []
                    }]
                })
            )
        );
    } else {
        eprintln!(
            "  {} {code}: {message}\n    --> {}:{line}:{col}",
            "❌".red(),
            file.display()
        );
    }
    process::exit(1);
}

fn main() {
    let cli = Cli::parse();
    let _ = FORMAT.set(cli.format);

    match cli.command {
        Commands::Check {
            file,
            show_smt,
            show_safety,
            include_asis,
            strict,
        } => {
            let ok = check::run(
                &file,
                check::CheckOptions {
                    show_smt,
                    show_safety,
                    include_asis,
                    strict,
                    extra_annotations: cli.allow_annotation.clone(),
                },
                cli.format,
            );
            if !ok {
                process::exit(1);
            }
        }
        Commands::Parse { file } => cmd_parse(&file),
        Commands::Symbols { path } => match symbols::collect(&path) {
            Ok((program, files)) => println!(
                "{}",
                artifact(
                    "intent.symbols",
                    serde_json::json!({ "mode": if program { "program" } else { "file" }, "root": display(&path) }),
                    &serde_json::json!({ "files": files }),
                )
            ),
            Err(e) => fail(&path, "E0010", e, 1, 1),
        },
        Commands::Coverage { file } => cmd_coverage(&file, cli.format),
        Commands::Testspec { file } => cmd_testspec(&file, cli.format),
        Commands::Diff { old, new } => cmd_diff(&old, &new, cli.format),
        Commands::Impact { old, new } => cmd_impact(&old, &new, cli.format),
        Commands::Explain { file, target } => cmd_explain(&file, &target, cli.format),
        Commands::Trace { file, facts } => cmd_trace(&file, facts, cli.format),
        Commands::Accept { command } => match command {
            AcceptCommands::Check {
                file,
                binding,
                strict,
            } => cmd_accept_check(&file, binding, strict, cli.format),
            AcceptCommands::Gen { file, binding, out } => cmd_accept_gen(&file, binding, &out),
            AcceptCommands::Run {
                file,
                binding,
                out,
                gate,
            } => cmd_accept_run(&file, binding, &out, gate, cli.format),
        },
    }
}

fn read_file(path: &PathBuf) -> String {
    match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{} cannot read {}: {e}",
                "error:".red().bold(),
                path.display()
            );
            process::exit(1);
        }
    }
}

/// Load a file with its imports resolved (the flattened program); exit on
/// load or resolution errors.
fn parse_or_die(path: &PathBuf) -> intent_lang_syntax::ast::Program {
    let mut loader = intent_lang_core::program::Loader::new();
    match intent_lang_core::program::resolve_file(&mut loader, path) {
        Ok(r) => {
            if let Some(d) = r.diagnostics.iter().find(|d| d.level == DiagLevel::Error) {
                let (line, col) = offset_to_line_col(&r.source, d.span.start);
                fail(path, &d.code, d.message.clone(), line, col);
            }
            r.program
        }
        Err(intent_lang_core::program::LoadError::Parse { message, span }) => {
            let source = std::fs::read_to_string(path).unwrap_or_default();
            let (line, col) = offset_to_line_col(&source, span.start);
            fail(path, "PARSE", message, line, col)
        }
        Err(intent_lang_core::program::LoadError::Io(m)) => fail(path, "E0010", m, 1, 1),
    }
}

// ── trace ───────────────────────────────────────────────────────

fn cmd_trace(path: &PathBuf, facts_arg: Option<PathBuf>, fmt: OutputFormat) {
    let intent_source = read_file(path);
    let facts_path = facts_arg.unwrap_or_else(|| facts::conventional_facts_path(path));

    let facts_source = match std::fs::read_to_string(&facts_path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!(
                "{} cannot read facts document {}: {e}\n  {} by convention a facts document sits \
                 next to its .intent and is named after the same domain, e.g. \
                 `<domain>.facts.md`. Pass --facts <path> to override.",
                "error:".red().bold(),
                facts_path.display(),
                "=".dimmed(),
            );
            process::exit(1);
        }
    };

    let report = facts::audit(
        &path.file_name().unwrap_or_default().to_string_lossy(),
        &facts_path.file_name().unwrap_or_default().to_string_lossy(),
        &intent_source,
        &facts_source,
    );

    match fmt {
        OutputFormat::Json => println!(
            "{}",
            artifact("intent.trace_report", serde_json::json!({}), &report)
        ),
        OutputFormat::Text => print_trace_report(&report),
    }

    if !report.ok() {
        process::exit(1);
    }
}

fn print_trace_report(report: &facts::TraceReport) {
    println!(
        "\n  {} {} against {}\n",
        "Tracing".bold(),
        report.intent_file.cyan(),
        report.facts_file.cyan()
    );

    // Stated up front and unconditionally: a parser that silently understood
    // fewer facts than the document holds would otherwise be indistinguishable
    // from a translation that dropped them.
    let by_kind: Vec<String> = report
        .parsed
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    println!(
        "  {} parsed {} facts ({})",
        "ℹ️".blue(),
        report.parsed_total.to_string().bold(),
        if by_kind.is_empty() {
            "none".to_string()
        } else {
            by_kind.join(" / ")
        }
    );
    let by_status: Vec<String> = report
        .statuses
        .iter()
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    println!("     review status: {}\n", by_status.join(" / "));

    for w in &report.parse_warnings {
        println!("  {} {} (line {})", "⚠️".yellow(), w.text.yellow(), w.line);
    }
    if !report.parse_warnings.is_empty() {
        println!();
    }

    let section = |title: &str, facts: &[facts::Fact]| {
        if facts.is_empty() {
            return;
        }
        println!("  {} {}", "❌".red(), title.red().bold());
        for f in facts {
            println!(
                "       {}  {}",
                f.id.yellow(),
                truncate(&f.statement, 68).dimmed()
            );
        }
        println!();
    };

    section(
        "confirmed facts with no clause in the .intent:",
        &report.confirmed_without_clause,
    );
    section(
        "SUS/UNK facts still in draft — the confirmation gate was skipped:",
        &report.undecided_suspicions,
    );
    section(
        "referenced facts that are not confirmed:",
        &report.references_not_confirmed,
    );

    if !report.dangling_references.is_empty() {
        println!(
            "  {} {}",
            "❌".red(),
            "fact_ids referenced by the .intent but absent from the facts document:"
                .red()
                .bold()
        );
        for id in &report.dangling_references {
            println!("       {}", id.yellow());
        }
        println!();
    }

    if report.ok() {
        println!(
            "  {} every confirmed fact maps to a clause; no undecided suspicions\n",
            "✅".green()
        );
    }
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let head: String = s.chars().take(max_chars).collect();
    format!("{head}…")
}

// ── coverage ────────────────────────────────────────────────────

fn cmd_coverage(path: &PathBuf, fmt: OutputFormat) {
    let prog = parse_or_die(path);
    let _ = check_program(&prog);
    let report = coverage_report(&prog);
    match fmt {
        OutputFormat::Json => {
            println!(
                "{}",
                artifact(
                    "intent.coverage_report",
                    serde_json::json!({ "file": display(path) }),
                    &report
                )
            );
        }
        OutputFormat::Text => {
            println!("\n  {} {}\n", "Coverage".bold(), path.display());
            if report.coverages.is_empty() {
                println!(
                    "  {} no `coverage` declarations found in this file",
                    "ℹ️".blue()
                );
                return;
            }
            for s in &report.coverages {
                println!(
                    "  {} {} — {}/{} combinations covered",
                    if s.uncovered.is_empty() {
                        "✅".green().to_string()
                    } else {
                        "⚠️".yellow().to_string()
                    },
                    s.name.cyan().bold(),
                    s.covered,
                    s.total_combinations
                );
                if !s.uncovered.is_empty() {
                    println!("    {}", "Uncovered combinations:".yellow());
                    for combo in s.uncovered.iter().take(20) {
                        let parts: Vec<String> =
                            combo.iter().map(|(k, v)| format!("{k}={v}")).collect();
                        println!("      • {}", parts.join(", "));
                    }
                    if s.uncovered.len() > 20 {
                        println!("      … {} more", s.uncovered.len() - 20);
                    }
                }
                println!();
            }
        }
    }
}

// ── testspec ────────────────────────────────────────────────────

fn cmd_testspec(path: &PathBuf, fmt: OutputFormat) {
    let prog = parse_or_die(path);
    let _ = check_program(&prog);
    let spec = ana_testspec(&prog);
    match fmt {
        OutputFormat::Json => {
            println!(
                "{}",
                artifact(
                    "intent.testspec",
                    serde_json::json!({ "file": display(path) }),
                    &spec
                )
            );
        }
        OutputFormat::Text => {
            println!("\n  {} {}\n", "Testspec".bold(), path.display());
            for it in &spec.intents {
                let lc = match it.lifecycle {
                    Lifecycle::AsIs => "[asis]".yellow().to_string(),
                    Lifecycle::ToBe => "[tobe]".cyan().to_string(),
                    Lifecycle::Current => "".to_string(),
                };
                println!("  {} {} {}", "intent".bold(), it.intent.cyan(), lc);
                println!("    params: {}", it.params.join(", "));
                for (i, sc) in it.scenarios.iter().enumerate() {
                    println!("    {:2}. {}", i + 1, sc.label.bold());
                    if !sc.assumptions.is_empty() {
                        println!("        given: {}", sc.assumptions.join(" && "));
                    }
                    println!("        expect: {}", sc.expected);
                }
                println!();
            }
        }
    }
}

// ── diff ────────────────────────────────────────────────────────

fn cmd_diff(old: &PathBuf, new: &PathBuf, fmt: OutputFormat) {
    let p_old = parse_or_die(old);
    let p_new = parse_or_die(new);
    let report = ana_diff(&p_old, &p_new);
    match fmt {
        OutputFormat::Json => {
            println!(
                "{}",
                artifact(
                    "intent.diff",
                    serde_json::json!({ "old_file": display(old), "new_file": display(new) }),
                    &report
                )
            );
        }
        OutputFormat::Text => print_diff(&report),
    }
}

fn print_diff(r: &intent_lang_core::analysis::DiffReport) {
    println!(
        "\n  {} {} added · {} removed · {} modified · {} potentially-breaking\n",
        "Diff:".bold(),
        r.summary.added,
        r.summary.removed,
        r.summary.modified,
        r.summary.potentially_breaking.to_string().red().bold()
    );
    for c in &r.changes {
        match c {
            Change::Added { decl_kind, name } => {
                println!("  {} {} {}", "➕".green(), decl_kind, name.green().bold());
            }
            Change::Removed { decl_kind, name } => {
                println!("  {} {} {}", "➖".red(), decl_kind, name.red().bold());
            }
            Change::Modified {
                decl_kind,
                name,
                classification,
                details,
            } => {
                let label = match classification {
                    ModificationKind::Loosened => "loosened".green().to_string(),
                    ModificationKind::Tightened => "TIGHTENED".red().bold().to_string(),
                    ModificationKind::Reshaped => "reshaped".yellow().to_string(),
                };
                println!(
                    "  {} {} {} — {}",
                    "✎".yellow(),
                    decl_kind,
                    name.cyan().bold(),
                    label
                );
                for d in details {
                    println!("      {d}");
                }
            }
        }
    }
    println!();
}

// ── impact ──────────────────────────────────────────────────────

fn cmd_impact(old: &PathBuf, new: &PathBuf, fmt: OutputFormat) {
    let p_old = parse_or_die(old);
    let p_new = parse_or_die(new);
    let report = ana_impact(&p_old, &p_new);
    match fmt {
        OutputFormat::Json => {
            println!(
                "{}",
                artifact(
                    "intent.impact",
                    serde_json::json!({ "old_file": display(old), "new_file": display(new) }),
                    &report
                )
            );
        }
        OutputFormat::Text => {
            print_diff(&report.diff);
            println!(
                "  {} {}",
                "Affected goals:".bold(),
                if report.affected_goals.is_empty() {
                    "(none)".to_string()
                } else {
                    report.affected_goals.join(", ")
                }
            );
            println!(
                "  {} {}",
                "Affected coverages:".bold(),
                if report.affected_coverages.is_empty() {
                    "(none)".to_string()
                } else {
                    report.affected_coverages.join(", ")
                }
            );
            println!();
        }
    }
}

// ── explain ─────────────────────────────────────────────────────

fn cmd_explain(path: &PathBuf, target: &str, fmt: OutputFormat) {
    let prog = parse_or_die(path);
    let _ = check_program(&prog);
    match ana_explain(&prog, target) {
        None => {
            eprintln!(
                "  {} no intent/safety/goal named `{}` in {}",
                "❌".red(),
                target,
                path.display()
            );
            process::exit(1);
        }
        Some(report) => match fmt {
            OutputFormat::Json => {
                println!(
                    "{}",
                    artifact(
                        "intent.explanation",
                        serde_json::json!({ "file": display(path) }),
                        &report
                    )
                );
            }
            OutputFormat::Text => {
                println!(
                    "\n  {} {} ({})\n",
                    "Explain".bold(),
                    report.target.cyan().bold(),
                    report.subject_kind
                );
                println!("  {}\n", report.plain_english);
                if !report.clauses.is_empty() {
                    println!("  {}", "Clauses:".bold());
                    for c in &report.clauses {
                        println!("    • [{}] {}", c.kind, c.formal);
                        println!("        ↳ {}", c.natural);
                    }
                    println!();
                }
                if let Some(e) = &report.satisfying_example {
                    println!("  {} {}", "Satisfying example:".green(), e);
                }
                if let Some(e) = &report.violating_example {
                    println!("  {} {}", "Violating example:".red(), e);
                }
                println!();
            }
        },
    }
}

// ── accept (RFC: executable-acceptance, M-A1) ───────────────────

fn default_binding_path(file: &PathBuf) -> PathBuf {
    let mut p = file.clone();
    let name = p
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    p.set_file_name(format!("{name}.bind.toml"));
    p
}

/// Shared front half of gen/run: parse, typecheck (errors are fatal —
/// goal A is the gate for goal B), verify (V0020 must block acceptance),
/// load binding, generate tests + manifest, write them to `out`.
fn accept_generate(
    file: &PathBuf,
    binding_path: &PathBuf,
    out: &PathBuf,
) -> (
    intent_lang_accept::codegen::Manifest,
    PathBuf, // test file path
) {
    let prog = parse_or_die(file);
    let diags = check_program(&prog);
    let mut fatal = false;
    for d in diags.iter().filter(|d| d.level == DiagLevel::Error) {
        eprintln!("  {} {}", "❌".red(), d);
        fatal = true;
    }
    if fatal {
        eprintln!(
            "\n  {} requirements must typecheck before acceptance (goal A gates goal B)",
            "error:".red().bold()
        );
        process::exit(2);
    }

    let binding = match intent_lang_accept::binding::load_binding(binding_path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("  {} {e}", "❌".red());
            process::exit(2);
        }
    };
    let check = intent_lang_accept::check::check_binding(&prog, &binding, false);
    for f in &check.findings {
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
    if !check.ok {
        eprintln!(
            "\n  {} the binding does not match the requirements (see `intent accept check`)",
            "error:".red().bold()
        );
        process::exit(2);
    }

    let gen =
        match intent_lang_accept::codegen::generate(&intent_lang_accept::codegen::GenRequest {
            prog: &prog,
            binding: &binding,
            intent_file: file,
            binding_file: binding_path,
            out_dir: out,
        }) {
            Ok(g) => g,
            Err(e) => {
                eprintln!("  {} {e}", "❌".red());
                process::exit(2);
            }
        };

    for dir in [Some(out.as_path()), gen.test_path.parent()]
        .into_iter()
        .flatten()
    {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("  {} cannot create {}: {e}", "❌".red(), dir.display());
            process::exit(2);
        }
    }
    let write = |path: &std::path::Path, text: &str| {
        if let Err(e) = std::fs::write(path, text) {
            eprintln!("  {} cannot write {}: {e}", "❌".red(), path.display());
            process::exit(2);
        }
    };
    write(&gen.test_path, &gen.test_code);
    write(
        &out.join("acceptance_manifest.json"),
        &artifact(
            "intent.acceptance_manifest",
            serde_json::json!({}),
            &gen.manifest,
        ),
    );

    (gen.manifest, gen.test_path)
}

fn cmd_accept_check(file: &PathBuf, binding: Option<PathBuf>, strict: bool, fmt: OutputFormat) {
    let binding_path = binding.unwrap_or_else(|| default_binding_path(file));
    let prog = parse_or_die(file);
    let binding = match intent_lang_accept::binding::load_binding(&binding_path) {
        Ok(b) => b,
        Err(e) => {
            if matches!(fmt, OutputFormat::Json) {
                fail(&binding_path, "BINDING", e.to_string(), 1, 1);
            }
            eprintln!("  {} {e}", "❌".red());
            process::exit(2);
        }
    };
    let report = intent_lang_accept::check::check_binding(&prog, &binding, strict);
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

fn cmd_accept_gen(file: &PathBuf, binding: Option<PathBuf>, out: &PathBuf) {
    let binding_path = binding.unwrap_or_else(|| default_binding_path(file));
    let (manifest, test_path) = accept_generate(file, &binding_path, out);

    println!(
        "\n  {} {} test(s), {} machine clause(s), {} manual item(s)",
        "Generated".bold(),
        manifest.tests.len().to_string().cyan(),
        manifest.machine_clause_ids.len().to_string().cyan(),
        manifest.manual_items.len().to_string().yellow()
    );
    println!("    tests:    {}", test_path.display());
    println!(
        "    manifest: {}",
        out.join("acceptance_manifest.json").display()
    );
    if !manifest.manual_items.is_empty() {
        println!(
            "\n  {}",
            "Manual checklist (D7 — never silently skipped):"
                .yellow()
                .bold()
        );
        for m in &manifest.manual_items {
            println!("    • {} — {}", m.clause_id.yellow(), m.reason);
        }
    }
    println!();
}

fn cmd_accept_run(
    file: &PathBuf,
    binding: Option<PathBuf>,
    out: &PathBuf,
    gate: GateModeArg,
    fmt: OutputFormat,
) {
    use intent_lang_accept::report::{build_report, GateMode};

    let binding_path = binding.unwrap_or_else(|| default_binding_path(file));
    let (manifest, _) = accept_generate(file, &binding_path, out);

    let results = match intent_lang_accept::adapter::run_tests(&manifest, out) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("  {} {e}", "❌".red());
            process::exit(2);
        }
    };

    let mode = match gate {
        GateModeArg::Strict => GateMode::Strict,
        GateModeArg::Lenient => GateMode::Lenient,
    };
    let report = build_report(&manifest, &results, mode);

    let report_path = out.join("acceptance_report.json");
    std::fs::write(
        &report_path,
        artifact("intent.acceptance_report", serde_json::json!({}), &report),
    )
    .expect("write report");

    match fmt {
        OutputFormat::Json => {
            println!(
                "{}",
                artifact("intent.acceptance_report", serde_json::json!({}), &report)
            );
        }
        OutputFormat::Text => {
            println!(
                "\n  {} {} — adapter {}\n",
                "Acceptance".bold(),
                report.file.cyan(),
                report.adapter
            );
            for c in &report.clauses {
                match c.status.as_str() {
                    "passed" => println!(
                        "  {} {} — passed ({} scenario(s))",
                        "✅".green(),
                        c.id.green(),
                        c.scenarios
                    ),
                    "failed" => {
                        println!(
                            "  {} {} — {}",
                            "❌".red(),
                            c.id.red().bold(),
                            "FAILED".red().bold()
                        );
                        if let Some(d) = &c.detail {
                            println!("       {}", d);
                        }
                        if let Some(s) = &c.scenario {
                            println!("       scenario: {s}");
                        }
                    }
                    "blocked" => println!(
                        "  {} {} — blocked ({})",
                        "⚠️".yellow(),
                        c.id.yellow(),
                        c.reason.as_deref().unwrap_or("")
                    ),
                    _ => println!(
                        "  {} {} — manual-pending ({})",
                        "🟡".yellow(),
                        c.id.yellow(),
                        c.reason.as_deref().unwrap_or("")
                    ),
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
            println!(
                "\n  {} {} passed · {} failed · {} manual-pending · gate[{}] = {}\n",
                "Summary:".bold(),
                report.summary.passed.to_string().green(),
                report.summary.failed.to_string().red(),
                report.summary.manual_pending.to_string().yellow(),
                report.gate.mode,
                if report.gate.verdict == "pass" {
                    report.gate.verdict.green().bold().to_string()
                } else {
                    report.gate.verdict.red().bold().to_string()
                }
            );
            println!("    report: {}", report_path.display());
            println!();
        }
    }

    if report.gate.verdict == "fail" {
        process::exit(1);
    }
}

// ── parse ───────────────────────────────────────────────────────

fn cmd_parse(path: &PathBuf) {
    let source = read_file(path);
    match parse(&source) {
        Ok(prog) => {
            println!("{:#?}", prog);
        }
        Err(e) => {
            eprintln!("Parse error: {e}");
            process::exit(1);
        }
    }
}

fn offset_to_line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in source.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}
