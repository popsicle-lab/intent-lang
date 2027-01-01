mod accept;
mod check;
mod explore;
mod facts;
mod replay;
mod symbols;

use std::path::PathBuf;
use std::process;

use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use serde::Serialize;

use intent_lang_core::analysis::{
    coverage_report, explain as ana_explain, testspec as ana_testspec, Lifecycle,
};
use intent_lang_core::diff::{
    diff as ana_diff, impact as ana_impact, Change, ChangeKind, ClauseEffect, Comparison,
    DiffReport, Direction, Version,
};
use intent_lang_core::program::{discover, resolve_file, LoadError, Loader, ResolvedFile};
use intent_lang_core::smt::{SolverLimits, StateValue};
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
pub(crate) enum OutputFormat {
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
        /// creation edge / terminal state, missing examples, safety
        /// parameters bound under another name) as errors, and fail on
        /// theorems the verifier skips. Off by default because the tool
        /// cannot tell those apart from legitimate modeling choices; skills
        /// turn it on.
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
    /// Compare two versions of the requirements: which operations accept
    /// more or less than before, which promise more or less, which are only
    /// worded differently. Decided by the solver, with an example each
    Diff {
        /// A `.intent` file, or a directory compared as one program
        old: PathBuf,
        /// The same kind of path as `old`
        new: PathBuf,
    },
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
    /// Run the operations in every order a configuration allows, over channels
    /// that reorder, repeat or lose messages, and look for the shortest
    /// sequence that breaks a safety rule
    Explore {
        file: PathBuf,
        /// Objects, actions, channels and bounds (defaults to
        /// <file>.explore.toml)
        #[arg(long)]
        config: Option<PathBuf>,
        /// Leave a clause out, by ID, to see whether the search notices
        /// (repeatable)
        #[arg(long, value_name = "CLAUSE")]
        without: Vec<String>,
    },
    /// Run the counterexamples of `intent explore` against an implementation,
    /// step by step, through its acceptance binding
    Replay {
        /// Output of `intent --format json explore`
        trace: PathBuf,
        /// Defaults to <file>.bind.toml
        #[arg(long)]
        binding: Option<PathBuf>,
        /// Replay only the counterexample to this rule
        #[arg(long)]
        rule: Option<String>,
        #[arg(long, default_value = "intent-replay")]
        out: PathBuf,
    },
    /// Executable acceptance pipeline (RFC: executable-acceptance)
    Accept {
        #[command(subcommand)]
        command: AcceptCommands,
    },
}

#[derive(Subcommand)]
enum AcceptCommands {
    /// Validate a binding (and external coverage tags) against the
    /// requirements without generating or running anything: dead entries,
    /// unknown placeholders, unbound intents, dangling clause tags
    Check {
        file: PathBuf,
        /// Binding file (defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Option<PathBuf>,
        /// External coverage (JUnit XML or intent.external_coverage JSON)
        /// whose clause tags must name clauses of the requirements
        /// (repeatable)
        #[arg(long)]
        coverage: Vec<PathBuf>,
        /// Intents with neither an `ops` nor a `manual` entry are errors
        #[arg(long)]
        strict: bool,
    },
    /// Generate tests + manifest from .intent + binding(s) (deterministic)
    Gen {
        file: PathBuf,
        /// Binding file (repeatable; defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Vec<PathBuf>,
        /// Output directory; each binding's manifest goes to <out>/<name>/
        #[arg(long, default_value = "intent-accept")]
        out: PathBuf,
    },
    /// gen + run the tests of every binding + merge them and external
    /// coverage by clause into one intent.acceptance_report
    Run {
        file: PathBuf,
        /// Binding file (repeatable; defaults to <file>.bind.toml)
        #[arg(long)]
        binding: Vec<PathBuf>,
        /// External coverage: JUnit XML with `intent` properties, or
        /// intent.external_coverage JSON (repeatable)
        #[arg(long)]
        coverage: Vec<PathBuf>,
        /// Output directory for generated tests and report
        #[arg(long, default_value = "intent-accept")]
        out: PathBuf,
        /// Gate mode: strict (manual-pending, skipped and unexercised fail
        /// too) or lenient
        #[arg(long, value_enum, default_value_t = GateModeArg::Strict)]
        gate: GateModeArg,
        /// `fail`: the tests were generated before the implementation; the
        /// gate passes when there are some and every one saw a clause violated
        #[arg(long, value_enum, default_value_t = ExpectArg::Pass)]
        expect: ExpectArg,
    },
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum ExpectArg {
    Pass,
    Fail,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
enum GateModeArg {
    Strict,
    Lenient,
}

/// `0.3.0 (4f0b780)` — the commit tells a release build from a build of main.
const VERSION: &str = env!("INTENT_VERSION");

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

fn schema_version(kind: &str) -> u32 {
    match kind {
        "intent.acceptance_report" | "intent.diff" | "intent.impact" => 2,
        _ => check::SCHEMA_VERSION,
    }
}

/// Exit code of [`fail`]. Commands for which 1 is a result of its own, a
/// counterexample or a failed gate, set 2.
static FAILURE_EXIT: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);

static FORMAT: std::sync::OnceLock<OutputFormat> = std::sync::OnceLock::new();

/// Serialize an artifact: `kind`, `schema_version` and `tool` first, then
/// `head` (e.g. `file`), then the body's own fields.
pub(crate) fn artifact<T: Serialize>(kind: &str, head: serde_json::Value, body: &T) -> String {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), kind.into());
    out.insert("schema_version".into(), schema_version(kind).into());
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

pub(crate) fn json_mode() -> bool {
    matches!(FORMAT.get(), Some(OutputFormat::Json))
}

pub(crate) fn error_artifact(
    file: &std::path::Path,
    code: &str,
    message: &str,
    line: usize,
    col: usize,
) -> String {
    artifact(
        "intent.error",
        serde_json::json!({ "file": display(file) }),
        &serde_json::json!({
            "diagnostics": [{
                "level": "error", "code": code, "message": message,
                "file": display(file), "line": line, "col": col, "notes": []
            }]
        }),
    )
}

/// In JSON mode, failures are an `intent.error` artifact on stdout.
pub(crate) fn fail(
    file: &std::path::Path,
    code: &str,
    message: String,
    line: usize,
    col: usize,
) -> ! {
    if json_mode() {
        println!("{}", error_artifact(file, code, &message, line, col));
    } else {
        eprintln!(
            "  {} {code}: {message}\n    --> {}:{line}:{col}",
            "❌".red(),
            file.display()
        );
    }
    process::exit(FAILURE_EXIT.load(std::sync::atomic::Ordering::Relaxed));
}

fn main() {
    let cli = Cli::parse();
    let _ = FORMAT.set(cli.format);

    if matches!(
        cli.command,
        Commands::Explore { .. }
            | Commands::Replay { .. }
            | Commands::Accept {
                command: AcceptCommands::Run { .. }
            }
    ) {
        FAILURE_EXIT.store(2, std::sync::atomic::Ordering::Relaxed);
    }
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
            Ok(s) => println!(
                "{}",
                artifact(
                    "intent.symbols",
                    serde_json::json!({ "mode": if s.program { "program" } else { "file" }, "root": display(&path) }),
                    &serde_json::json!({ "product": s.product, "lifecycles": s.lifecycles, "files": s.files }),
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
        Commands::Explore {
            file,
            config,
            without,
        } => explore::run(&file, config, &without, cli.format),
        Commands::Replay {
            trace,
            binding,
            rule,
            out,
        } => replay::run(&trace, binding, rule.as_deref(), &out, cli.format),
        Commands::Accept { command } => match command {
            AcceptCommands::Check {
                file,
                binding,
                coverage,
                strict,
            } => accept::check(&file, binding, &coverage, strict, cli.format),
            AcceptCommands::Gen { file, binding, out } => accept::gen(&file, binding, &out),
            AcceptCommands::Run {
                file,
                binding,
                coverage,
                out,
                gate,
                expect,
            } => accept::run(
                &file,
                accept::RunArgs {
                    bindings: binding,
                    coverage,
                    out,
                    gate: match gate {
                        GateModeArg::Strict => intent_lang_accept::report::GateMode::Strict,
                        GateModeArg::Lenient => intent_lang_accept::report::GateMode::Lenient,
                    },
                    expect: match expect {
                        ExpectArg::Pass => intent_lang_accept::report::Expect::Pass,
                        ExpectArg::Fail => intent_lang_accept::report::Expect::Fail,
                    },
                },
                cli.format,
            ),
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
pub(crate) fn parse_or_die(path: &PathBuf) -> intent_lang_syntax::ast::Program {
    resolve_or_die(&mut Loader::new(), path).program
}

pub(crate) fn resolve_or_die(loader: &mut Loader, path: &std::path::Path) -> ResolvedFile {
    match resolve_file(loader, path) {
        Ok(r) => {
            if let Some(d) = r.diagnostics.iter().find(|d| d.level == DiagLevel::Error) {
                let (line, col) = offset_to_line_col(&r.source, d.span.start);
                fail(path, &d.code, d.message.clone(), line, col);
            }
            r
        }
        Err(LoadError::Parse { message, span }) => {
            let source = std::fs::read_to_string(path).unwrap_or_default();
            let (line, col) = offset_to_line_col(&source, span.start);
            fail(path, "PARSE", message, line, col)
        }
        Err(LoadError::Io(m)) => fail(path, "E0010", m, 1, 1),
    }
}

/// A file with its imports, or every `.intent` file under a directory.
fn version_or_die(root: &std::path::Path) -> Version {
    let paths = if root.is_dir() {
        discover(root).unwrap_or_else(|e| {
            let message = format!("cannot read {}: {e}", root.display());
            fail(root, "E0010", message, 1, 1)
        })
    } else {
        vec![root.to_path_buf()]
    };
    let mut loader = Loader::new();
    Version {
        root: root.to_path_buf(),
        files: paths
            .iter()
            .map(|p| resolve_or_die(&mut loader, p))
            .collect(),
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

/// Bounds one question to the solver. The resource limit decides, so that a
/// diff does not depend on how busy the machine is; the timeout is a backstop.
const DIFF_LIMITS: SolverLimits = SolverLimits {
    timeout_ms: 10_000,
    resources: Some(3_000_000),
};

/// Load both versions; the `mode` / `old` / `new` head of their artifact.
fn versions_or_die(old: &PathBuf, new: &PathBuf) -> (Version, Version, serde_json::Value) {
    if old.is_dir() != new.is_dir() && old.exists() && new.exists() {
        fail(
            new,
            "E0010",
            "compare two files or two directories, not one of each".to_string(),
            1,
            1,
        );
    }
    let mode = if old.is_dir() { "program" } else { "file" };
    (
        version_or_die(old),
        version_or_die(new),
        serde_json::json!({ "mode": mode, "old": display(old), "new": display(new) }),
    )
}

fn cmd_diff(old: &PathBuf, new: &PathBuf, fmt: OutputFormat) {
    let (v_old, v_new, head) = versions_or_die(old, new);
    let report = ana_diff(&v_old, &v_new, &DIFF_LIMITS);
    match fmt {
        OutputFormat::Json => println!("{}", artifact("intent.diff", head, &report)),
        OutputFormat::Text => print_diff(&report),
    }
}

/// `b.expired = true, b.deleted = false → true`
fn example_text(values: &[StateValue]) -> String {
    if values.is_empty() {
        return "any state".to_string();
    }
    intent_lang_core::smt::Counterexample {
        values: values.to_vec(),
    }
    .to_string()
}

fn direction_text(c: &Comparison) -> String {
    let text = c.direction.as_str();
    match c.direction {
        Direction::Unchanged => text.dimmed().to_string(),
        Direction::Equivalent | Direction::Tighter | Direction::Stronger => {
            text.green().to_string()
        }
        Direction::Looser | Direction::Weaker | Direction::Mixed => text.red().bold().to_string(),
        Direction::Undetermined => text.yellow().bold().to_string(),
    }
}

fn print_change(change: &Change) {
    let (icon, name) = match change.kind {
        ChangeKind::Added => ("➕".green(), change.name.green().bold()),
        ChangeKind::Removed => ("➖".red(), change.name.red().bold()),
        ChangeKind::Modified => ("✎".yellow(), change.name.cyan().bold()),
    };
    let flag = if change.potentially_breaking {
        format!(" {}", "[potentially breaking]".red())
    } else {
        String::new()
    };
    println!("  {icon} {} {name}{flag}", change.decl_kind.as_str());
    let Some(c) = &change.comparison else {
        if change.kind == ChangeKind::Modified {
            for d in &change.details {
                println!("      {d}");
            }
        }
        return;
    };
    for (part, cmp, lost, gained) in [
        (
            "precondition",
            &c.precondition,
            "no longer accepted",
            "now accepted",
        ),
        (
            "postcondition",
            &c.postcondition,
            "no longer allowed",
            "now allowed",
        ),
    ] {
        println!("      {part}: {}", direction_text(cmp));
        if let Some(r) = &cmp.reason {
            println!("        {}", r.message);
        }
        for (label, values) in [(lost, &cmp.excluded), (gained, &cmp.admitted)] {
            if let Some(v) = values {
                println!("        {label}, e.g. {}", example_text(v));
            }
        }
    }
    for cl in &c.clauses {
        let sign = match cl.change {
            ChangeKind::Removed => "-",
            _ => "+",
        };
        let effect = match cl.effect {
            ClauseEffect::Implied => " (no effect: implied by the other version)".dimmed(),
            ClauseEffect::ChangesBehavior | ClauseEffect::Undetermined => "".normal(),
        };
        let reject = if cl.else_reject { " else reject" } else { "" };
        println!(
            "      {sign} {}: {}{reject}{effect}",
            cl.clause_kind, cl.text
        );
    }
    for (what, ids) in [
        ("violating it must now be rejected", &c.reject.added),
        ("violating it need no longer be rejected", &c.reject.removed),
    ] {
        for id in ids {
            println!("      {id}: {what}");
        }
    }
    for (what, paths) in [
        ("may now also modify", &c.frame.added),
        ("may no longer modify", &c.frame.removed),
    ] {
        if !paths.is_empty() {
            println!("      {what}: {}", paths.join(", "));
        }
    }
}

fn print_diff(r: &DiffReport) {
    let (s, ops) = (&r.summary, &r.summary.operations);
    println!(
        "\n  {} {} added · {} removed · {} modified · {} moved · {} potentially breaking",
        "Diff:".bold(),
        s.added,
        s.removed,
        s.modified,
        s.moved,
        s.potentially_breaking.to_string().red().bold()
    );
    println!(
        "  {} modified operation(s): {} only reworded, {} undetermined\n",
        ops.compared, ops.equivalent, ops.undetermined
    );
    for v in &r.assumed_renames {
        println!(
            "  {} {}.{} is taken to be the old {}",
            "note:".yellow(),
            v.enum_name,
            v.to,
            v.from
        );
    }
    let mut shown = std::collections::BTreeSet::new();
    let print_named = |names: &[String]| {
        for c in &r.changes {
            if c.goals.is_some() && names.contains(&c.name) {
                print_change(c);
            }
        }
    };
    for g in &r.goals {
        let group = g
            .group
            .as_deref()
            .map_or(String::new(), |t| format!(" ({t})"));
        println!("  {} {}{}", "goal".bold(), g.name.bold(), group.dimmed());
        let (again, first): (Vec<String>, Vec<String>) = g
            .operations
            .iter()
            .cloned()
            .partition(|o| shown.contains(o));
        print_named(&first);
        if !again.is_empty() {
            println!("  {} {}", "also:".dimmed(), again.join(", "));
        }
        shown.extend(first);
        println!();
    }
    if !r.unclaimed_operations.is_empty() {
        println!("  {}", "no goal".bold());
        print_named(&r.unclaimed_operations);
        println!();
    }
    for c in r.changes.iter().filter(|c| c.goals.is_none()) {
        print_change(c);
    }
    for m in &r.moved {
        println!(
            "  {} {} {}: {} → {}",
            "moved".dimmed(),
            m.decl_kind.as_str(),
            m.name,
            m.from,
            m.to
        );
    }
    println!();
}

// ── impact ──────────────────────────────────────────────────────

fn cmd_impact(old: &PathBuf, new: &PathBuf, fmt: OutputFormat) {
    let (v_old, v_new, head) = versions_or_die(old, new);
    let report = ana_impact(&v_old, &v_new, &DIFF_LIMITS);
    match fmt {
        OutputFormat::Json => println!("{}", artifact("intent.impact", head, &report)),
        OutputFormat::Text => {
            print_diff(&report.diff);
            let names = |xs: &[String]| {
                if xs.is_empty() {
                    "(none)".to_string()
                } else {
                    xs.join(", ")
                }
            };
            println!(
                "  {} {}",
                "Affected goals:".bold(),
                names(&report.affected_goals)
            );
            println!(
                "  {} {}\n",
                "Affected coverages:".bold(),
                names(&report.affected_coverages)
            );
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
