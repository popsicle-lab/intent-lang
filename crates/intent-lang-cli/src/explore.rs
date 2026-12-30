//! `intent explore` (rfc-bounded-exploration).
//!
//! Exit codes: 0 no counterexample within the bounds, 1 a counterexample,
//! 2 the search could not answer (unsupported model, invalid configuration,
//! states exhausted).

use std::path::{Path, PathBuf};
use std::process;

use colored::Colorize;
use intent_lang_core::explore::config::Config;
use intent_lang_core::explore::{
    explore, Assigned, Counterexample, Exploration, FindingKind, Step, StepKind, Verdict,
};
use sha2::{Digest, Sha256};

use crate::{artifact, display, fail, resolve_or_die, OutputFormat};

/// `<file>.explore.toml`.
fn default_config(file: &Path) -> PathBuf {
    let mut name = file.file_name().unwrap_or_default().to_os_string();
    name.push(".explore.toml");
    file.with_file_name(name)
}

/// Identifies what was explored: the sources with their imports, and the
/// configuration.
pub(crate) fn fingerprint(file: &intent_lang_core::program::ResolvedFile, config: &str) -> String {
    let mut hash = Sha256::new();
    let mut add = |text: &str| {
        hash.update(text.len().to_le_bytes());
        hash.update(text);
    };
    add(&file.source);
    let modules: std::collections::BTreeSet<&PathBuf> =
        file.foreign.iter().map(|s| &s.module).collect();
    for m in modules {
        add(&std::fs::read_to_string(m).unwrap_or_default());
    }
    add(config);
    let digest: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256:{digest}")
}

pub(crate) fn run(file: &Path, config: Option<PathBuf>, without: &[String], fmt: OutputFormat) {
    let config_path = config.unwrap_or_else(|| default_config(file));
    let text = std::fs::read_to_string(&config_path).unwrap_or_else(|e| {
        let message = format!("cannot read {}: {e}", config_path.display());
        unusable(&config_path, message, fmt)
    });
    let config: Config = toml::from_str(&text)
        .unwrap_or_else(|e| unusable(&config_path, e.to_string().trim().to_string(), fmt));
    let resolved = resolve_or_die(&mut intent_lang_core::program::Loader::new(), file);
    let errors: Vec<_> = intent_lang_core::typeck::check_program(&resolved.program)
        .into_iter()
        .filter(|d| d.level == intent_lang_core::DiagLevel::Error)
        .collect();
    if let Some(d) = errors.first() {
        let (line, col) = intent_lang_core::program::line_col(&resolved.source, d.span.start);
        fail(file, &d.code, d.message.clone(), line, col);
    }
    let result = explore(&resolved.program, &config, without);
    match fmt {
        OutputFormat::Json => println!(
            "{}",
            artifact(
                "intent.exploration",
                serde_json::json!({
                    "file": display(file),
                    "config": display(&config_path),
                    "fingerprint": fingerprint(&resolved, &text),
                    "bounds": {
                        "max_depth": config.model.max_depth,
                        "max_states": config.model.max_states,
                    },
                }),
                &result,
            )
        ),
        OutputFormat::Text => print(&result, file),
    }
    match result.verdict {
        Verdict::NoneFound => {}
        Verdict::Violated => process::exit(1),
        Verdict::ResourceExhausted | Verdict::Unsupported => process::exit(2),
    }
}

fn unusable(path: &Path, message: String, fmt: OutputFormat) -> ! {
    if matches!(fmt, OutputFormat::Json) {
        fail(path, "CONFIG", message, 1, 1);
    }
    eprintln!("  {} {}: {message}", "❌".red(), path.display());
    process::exit(2);
}

pub(crate) fn assigned(values: &[Assigned]) -> String {
    let all: Vec<String> = values
        .iter()
        .map(|a| format!("{} = {}", a.path, a.value))
        .collect();
    all.join(", ")
}

fn describe(s: &Step) -> String {
    let message = s.message.as_ref().map_or("", |m| m.label.as_str());
    let channel = s.channel.as_deref().unwrap_or_default();
    let operation = s.operation.as_deref().unwrap_or_default();
    let objects: Vec<String> = s
        .objects
        .iter()
        .filter(|(_, o)| Some(*o) != s.message.as_ref().map(|m| &m.label))
        .filter(|(_, o)| Some(*o) != s.sent.as_ref().map(|m| &m.label))
        .map(|(_, o)| o.clone())
        .collect();
    let on = if objects.is_empty() {
        String::new()
    } else {
        format!(" on {}", objects.join(", "))
    };
    match s.kind {
        StepKind::Action | StepKind::Resync => format!("{operation}{on}"),
        StepKind::Deliver => format!("{message} arrives: {operation}{on}"),
        StepKind::Drop => format!("{message} is lost"),
        StepKind::Disconnect => format!("{channel} disconnects"),
        StepKind::Reconnect => format!("{channel} reconnects"),
    }
}

pub(crate) fn print_trace(c: &Counterexample) {
    println!("      start: {}", assigned(&c.initial).dimmed());
    for s in &c.steps {
        println!("      {:2}. {}", s.n, describe(s).bold());
        if !s.inputs.is_empty() {
            println!("          with {}", assigned(&s.inputs));
        }
        if let Some(m) = &s.sent {
            println!("          sends {}: {}", m.label, assigned(&m.fields));
        }
        if s.repeats {
            println!("          and will arrive again");
        }
        if !s.rejected_by.is_empty() {
            println!("          rejected by {}", s.rejected_by.join(", "));
        }
        if !s.changes.is_empty() {
            let changes = intent_lang_core::smt::Counterexample {
                values: s.changes.clone(),
            };
            println!("          {changes}");
        }
    }
}

fn print(r: &Exploration, file: &Path) {
    println!(
        "\n  {} {}\n",
        "Exploring".bold(),
        file.display().to_string().cyan()
    );
    if !r.without.is_empty() {
        println!("  without {}\n", r.without.join(", ").yellow());
    }
    for p in &r.properties {
        let (icon, state) = if p.violated {
            ("❌".red(), "violated".red().bold())
        } else if p.checked == 0 {
            ("⚠️".yellow(), "never checked".yellow())
        } else {
            ("✅".green(), "no counterexample found".green())
        };
        let scope = match p.scope {
            intent_lang_core::explore::Scope::Always => "always",
            intent_lang_core::explore::Scope::Quiescent => "when nothing is under way",
        };
        println!(
            "  {icon} {} ({scope}) — {state}, checked {} time(s)",
            p.rule, p.checked
        );
    }
    for c in &r.counterexamples {
        let what = match c.kind {
            FindingKind::Property => "breaks",
            FindingKind::Unspecified => "leaves the requirements at",
            FindingKind::NoOutcome => "has no outcome at",
        };
        println!(
            "\n  {} step(s) {what} {}: {}\n",
            c.steps.len(),
            c.rule.red().bold(),
            c.text
        );
        print_trace(c);
    }
    let s = &r.stats;
    println!(
        "\n  {} state(s), {} transition(s), depth {}, {} with nothing under way",
        s.states, s.transitions, s.depth, s.quiescent_states
    );
    for (name, o) in &s.operations {
        if o.applied == 0 {
            println!("  {} `{name}` never ran", "⚠️".yellow());
        }
    }
    if !r.not_modeled.is_empty() {
        println!("  not in the model: {}", r.not_modeled.join(", ").dimmed());
    }
    if !r.limits_hit.is_empty() {
        println!("  bounds reached: {}", r.limits_hit.join(", "));
    }
    if !r.faults_off.is_empty() {
        println!("  switched off: {}", r.faults_off.join(", ").dimmed());
    }
    let verdict = match r.verdict {
        Verdict::Violated => "counterexample found".red().bold(),
        Verdict::NoneFound if r.complete => {
            "none found; every state these bounds allow was visited".green()
        }
        Verdict::NoneFound => "none found within the depth searched".green(),
        Verdict::ResourceExhausted => "ran out of states before the search was done".yellow(),
        Verdict::Unsupported => "cannot be explored".yellow(),
    };
    println!("  {verdict}");
    if let Some(reason) = &r.reason {
        println!("  {reason}");
    }
    println!();
}
