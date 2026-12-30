//! `intent replay` (rfc-bounded-exploration D6).
//!
//! Exit codes: 0 no trace was reproduced and all could be judged, 1 the
//! implementation broke a rule, 2 some trace could not be run or judged.

use std::path::{Path, PathBuf};
use std::process;

use colored::Colorize;
use intent_lang_accept::binding::load_binding;
use intent_lang_accept::codegen::{slug, GenRequest};
use intent_lang_accept::replay::{replay, Outcome, ReplayReport, Trace, Verdict};
use intent_lang_core::explore::FindingKind;
use intent_lang_core::program::Loader;

use crate::{artifact, display, explore, fail, resolve_or_die, OutputFormat};

pub(crate) fn run(
    trace_path: &Path,
    binding_path: Option<PathBuf>,
    rule: Option<&str>,
    out: &Path,
    fmt: OutputFormat,
) {
    let json = matches!(fmt, OutputFormat::Json);
    let stop = |path: &Path, message: String| -> ! {
        if json {
            fail(path, "REPLAY", message, 1, 1);
        }
        eprintln!("  {} {}: {message}", "❌".red(), path.display());
        process::exit(2);
    };
    let read = |path: &Path| {
        std::fs::read_to_string(path).unwrap_or_else(|e| stop(path, format!("cannot be read: {e}")))
    };
    let trace: Trace = serde_json::from_str(&read(trace_path)).unwrap_or_else(|e| {
        stop(
            trace_path,
            format!("not the JSON output of `intent explore`: {e}"),
        )
    });
    if trace.kind != "intent.exploration" {
        stop(
            trace_path,
            format!("expected `intent.exploration`, found `{}`", trace.kind),
        );
    }
    let file = PathBuf::from(&trace.file);
    let resolved = resolve_or_die(&mut Loader::new(), &file);
    let config = PathBuf::from(&trace.config);
    if explore::fingerprint(&resolved, &read(&config)) != trace.fingerprint {
        stop(
            trace_path,
            "the requirements or the configuration changed since; run `intent explore` again"
                .to_string(),
        );
    }
    let chosen: Vec<_> = trace
        .counterexamples
        .iter()
        .filter(|c| match rule {
            Some(r) => c.rule == r,
            None => c.kind == FindingKind::Property,
        })
        .collect();
    if chosen.is_empty() {
        let what = rule.map_or_else(
            || "it has no counterexample to a safety rule".to_string(),
            |r| format!("it has no counterexample to `{r}`"),
        );
        stop(trace_path, format!("nothing to replay: {what}"));
    }

    let binding_path = binding_path.unwrap_or_else(|| crate::accept::default_binding(&file));
    let binding =
        load_binding(&binding_path).unwrap_or_else(|e| stop(&binding_path, e.to_string()));
    let out_dir = out.join(slug(&binding.name(&binding_path)));
    let request = GenRequest {
        prog: &resolved.program,
        binding: &binding,
        intent_file: &file,
        binding_file: &binding_path,
        out_dir: &out_dir,
    };
    let replays: Vec<ReplayReport> = chosen
        .into_iter()
        .map(|c| replay(&request, &trace, c).unwrap_or_else(|e| stop(&binding_path, e.to_string())))
        .collect();
    match fmt {
        OutputFormat::Json => println!(
            "{}",
            artifact(
                "intent.replay",
                serde_json::json!({
                    "file": display(&file),
                    "binding": display(&binding_path),
                    "adapter": binding.meta.adapter.as_str(),
                    "fingerprint": trace.fingerprint,
                    "without": trace.without,
                }),
                &serde_json::json!({ "replays": replays }),
            )
        ),
        OutputFormat::Text => replays.iter().for_each(print),
    }
    let any = |v: &[Verdict]| replays.iter().any(|r| v.contains(&r.verdict));
    if any(&[Verdict::Reproduced]) {
        process::exit(1);
    }
    if any(&[Verdict::Unsupported, Verdict::Error]) {
        process::exit(2);
    }
}

fn print(r: &ReplayReport) {
    println!("\n  {} {}\n", "Replaying".bold(), r.rule.cyan());
    let mut before = &r.initial;
    for s in &r.steps {
        let changed: Vec<_> = s
            .observed
            .iter()
            .filter(|a| !before.contains(a))
            .cloned()
            .collect();
        before = &s.observed;
        let kind = serde_json::json!(s.kind);
        let operation = s.operation.as_deref().or(kind.as_str());
        let rejected = match s.observed_outcome {
            Some(Outcome::Rejected) => " rejected",
            _ => "",
        };
        println!(
            "    {:2}. {}{rejected}  {}",
            s.n,
            operation.unwrap_or_default().bold(),
            explore::assigned(&changed).dimmed()
        );
    }
    if let Some(d) = &r.first_divergence {
        println!(
            "\n  first differs from the trace at step {}: {} is {}, expected {}",
            d.step, d.path, d.observed, d.expected
        );
    }
    if !r.unobserved.is_empty() {
        println!("  not observed: {}", r.unobserved.join(", "));
    }
    let verdict = match r.verdict {
        Verdict::Reproduced => format!(
            "the implementation breaks the rule after step {}",
            r.violated_at.unwrap_or_default()
        )
        .red()
        .bold(),
        Verdict::NotReproduced => "the rule holds along this trace".green(),
        Verdict::Unsupported => "cannot be replayed with this binding".yellow(),
        Verdict::Error => "the implementation did not get through the trace".yellow(),
    };
    println!("  {verdict}");
    if let Some(reason) = &r.reason {
        println!("  {reason}");
    }
    println!();
}
