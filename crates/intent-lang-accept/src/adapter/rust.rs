//! `rust-cargo`: one `#[test]` (or `#[tokio::test]` with an async fixture)
//! per case in `<crate>/tests/<binding>_acceptance.rs`, run with
//! `cargo test --test <binding>_acceptance`.
//!
//! A case body returns `Result<(), String>` instead of panicking, so the
//! fixture teardown runs after a failed assertion; the test then panics
//! with the clause message. Every intent `Int` is an `i64`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use intent_lang_syntax::ast::BinOp;

use super::{
    binding_stem, call_expr, enum_from_binding, indent, init_expr, quote, read_expr, replay_call,
    replay_read, shown_location, snapshot_var, target_dir, CaseCx, Lang, RunError, RunRequest,
    RECORD_ENV, REJECTED_VALID, UNDECLARED_ERROR,
};
use crate::binding::{fill_template, Binding, RejectSignal};
use crate::codegen::{
    Case, Expect, GenError, GenRequest, InitValue, Lit, TExpr, Untranslatable, ValueTy,
};
use crate::replay::{Read, ReplayPlan, Var};
use crate::report::{Stage, TestResult};

pub(crate) struct Rust;

fn ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum",
        "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move",
        "mut", "pub", "ref", "return", "self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where", "while", "abstract", "become", "box", "do", "final",
        "macro", "override", "priv", "try", "typeof", "unsized", "virtual", "yield", "world",
        "result", "outcome",
    ];
    if KEYWORDS.contains(&name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

fn lit(binding: &Binding, l: &Lit) -> Result<String, Untranslatable> {
    match l {
        Lit::Int(v) => Ok(v.to_string()),
        Lit::Bool(b) => Ok(b.to_string()),
        Lit::Str(s) => Ok(quote(s)),
        Lit::Enum { ty, variant } => enum_from_binding(binding, ty.as_deref(), variant),
        Lit::Absent(ty) => Err(Untranslatable::new(format!(
            "a `{ty}` value has no literal form in rust-cargo; give it in an example"
        ))),
    }
}

fn expr(binding: &Binding, e: &TExpr) -> Result<String, Untranslatable> {
    let rec = |x: &TExpr| expr(binding, x);
    Ok(match e {
        TExpr::Lit(l) => lit(binding, l)?,
        TExpr::Param(p) => ident(p),
        TExpr::Pre(path) => snapshot_var("pre", path),
        TExpr::Post(path) => snapshot_var("post", path),
        TExpr::Bin(l, op, r) => {
            let (l, r) = (rec(l)?, rec(r)?);
            let op = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                // SMT `div` and `mod` are euclidean.
                BinOp::Div => return Ok(format!("i64::div_euclid({l}, {r})")),
                BinOp::Mod => return Ok(format!("i64::rem_euclid({l}, {r})")),
                BinOp::Eq => "==",
                BinOp::Neq => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                BinOp::And => "&&",
                BinOp::Or => "||",
                BinOp::Implies => return Ok(format!("(!{l} || {r})")),
            };
            format!("({l} {op} {r})")
        }
        TExpr::Not(o) => format!("(!{})", rec(o)?),
        TExpr::Neg(o) => format!("(-{})", rec(o)?),
        TExpr::Ite(c, t, el) => {
            format!("(if {} {{ {} }} else {{ {} }})", rec(c)?, rec(t)?, rec(el)?)
        }
    })
}

fn snapshot(cx: &CaseCx, prefix: &str) -> Vec<String> {
    cx.paths
        .iter()
        .map(|p| {
            let var = snapshot_var(prefix, &p.path);
            let read = read_expr(cx, p, ident(p.param));
            match p.ty {
                ValueTy::Int => format!("let {var} = ({read}) as i64;"),
                _ => format!("let {var} = {read};"),
            }
        })
        .collect()
}

fn fail(message: String) -> String {
    format!("return Err(String::from({message}));")
}

fn at(name: &str, stage: Stage) -> String {
    format!(
        "intent_record(&[\"at\", {}, \"{}\"]);",
        quote(name),
        stage.as_str()
    )
}

fn violated(name: &str, clause_id: &str, message: &str) -> String {
    format!(
        "return Err(intent_violated({}, {}, {}));",
        quote(name),
        quote(clause_id),
        quote(message)
    )
}

/// The call; `intent_rejected` says whether it was rejected. Any other error
/// leaves the test.
fn call_lines(call: &str, pattern: &str) -> Vec<String> {
    vec![
        "let intent_rejected = {".to_string(),
        format!("    let result = {call};"),
        format!("    let rejected = matches!(result, Err({pattern}));"),
        "    if !rejected && result.is_err() {".to_string(),
        format!("        {}", fail(quote(UNDECLARED_ERROR))),
        "    }".to_string(),
        "    rejected".to_string(),
        "};".to_string(),
    ]
}

/// The test function `name`: `lines`, then the fixture around `body`, which
/// may leave early with `return Err(message)`.
fn function(b: &Binding, name: &str, mut lines: Vec<String>, mut body: Vec<String>) -> String {
    body.push(at(name, Stage::Teardown));
    body.push("Ok(())".to_string());

    let is_async = b.fixture.as_ref().is_some_and(|f| f.is_async);
    if let Some(f) = &b.fixture {
        lines.push(at(name, Stage::Setup));
        lines.push(format!("let mut world = {};", f.setup));
    }
    if is_async {
        lines.push("let outcome: Result<(), String> = async {".to_string());
        lines.extend(body.into_iter().map(|l| format!("    {l}")));
        lines.push("}".to_string());
        lines.push(".await;".to_string());
    } else {
        lines.push("let outcome = (|| -> Result<(), String> {".to_string());
        lines.extend(body.into_iter().map(|l| format!("    {l}")));
        lines.push("})();".to_string());
    }
    if let Some(teardown) = b.fixture.as_ref().and_then(|f| f.teardown.as_ref()) {
        let td = fill_template(teardown, &BTreeMap::from([("world", "world".to_string())]));
        lines.push(format!("{td};"));
    }
    lines.push("if let Err(message) = outcome {".to_string());
    lines.push("    panic!(\"{message}\");".to_string());
    lines.push("}".to_string());

    let header = if is_async {
        format!("#[tokio::test]\nasync fn {name}() {{\n")
    } else {
        format!("#[test]\nfn {name}() {{\n")
    };
    format!("{header}{}}}\n\n", indent(&lines, 1, "    "))
}

impl Lang for Rust {
    fn test_name(&self, base: &str) -> String {
        format!("accept_{base}")
    }

    fn test_path(&self, req: &GenRequest) -> PathBuf {
        target_dir(req)
            .join("tests")
            .join(format!("{}_acceptance.rs", binding_stem(req.binding_file)))
    }

    fn render_case(&self, cx: &CaseCx, name: &str, case: &Case) -> Result<String, Untranslatable> {
        let b = cx.binding;
        let mut body = vec![at(name, Stage::Construct)];
        for init in &case.inits {
            let value = init_expr(b, &init.value, &|l| lit(b, l))?;
            let var = ident(init.param);
            body.push(match &init.value {
                InitValue::Scalar(Lit::Int(_)) => format!("let {var}: i64 = {value};"),
                _ => format!("let mut {var} = {value};"),
            });
        }
        body.push(at(name, Stage::ReadBefore));
        body.extend(snapshot(cx, "pre"));
        body.push(at(name, Stage::Call));
        let call = call_expr(cx, &ident);
        match &case.expect {
            Expect::Apply(checks) => {
                let rejects = match &cx.op.reject {
                    Some(RejectSignal::Err { pattern }) => {
                        body.extend(call_lines(&call, pattern));
                        body.push("if intent_rejected {".to_string());
                        body.push(format!(
                            "    intent_record(&[\"rejected\", {}]);",
                            quote(name)
                        ));
                        body.push("}".to_string());
                        true
                    }
                    _ => {
                        body.push(format!("{call};"));
                        false
                    }
                };
                body.push(at(name, Stage::ReadAfter));
                body.extend(snapshot(cx, "post"));
                body.push(at(name, Stage::Check));
                for o in &case.observations {
                    body.push(format!(
                        "intent_record(&[\"held\", {}, {}, \"{}\", if {} {{ \"1\" }} else {{ \"0\" }}]);",
                        quote(name),
                        quote(&o.clause_id),
                        o.branch,
                        expr(b, &o.expr)?
                    ));
                }
                for c in checks {
                    body.push(format!("if !{} {{", expr(b, &c.expr)?));
                    body.push(format!("    {}", violated(name, &c.clause_id, &c.message)));
                    body.push("}".to_string());
                }
                if rejects {
                    body.push("if intent_rejected {".to_string());
                    body.push(format!("    {}", at(name, Stage::Call)));
                    body.push(format!("    {}", fail(quote(REJECTED_VALID))));
                    body.push("}".to_string());
                }
            }
            Expect::Reject { clause_id } => {
                let Some(RejectSignal::Err { pattern }) = &cx.op.reject else {
                    return Err(Untranslatable::new(
                        "reject_signal of another adapter".to_string(),
                    ));
                };
                body.extend(call_lines(&call, pattern));
                body.push("if !intent_rejected {".to_string());
                body.push(format!(
                    "    {}",
                    violated(
                        name,
                        clause_id,
                        "operation must be rejected, but it went through"
                    )
                ));
                body.push("}".to_string());
                body.push(at(name, Stage::ReadAfter));
                body.extend(snapshot(cx, "post"));
                body.push(at(name, Stage::Check));
                for p in cx.paths {
                    body.push(format!(
                        "if {} != {} {{",
                        snapshot_var("post", &p.path),
                        snapshot_var("pre", &p.path)
                    ));
                    body.push(format!(
                        "    {}",
                        violated(
                            name,
                            clause_id,
                            "rejected operation must leave state unchanged"
                        )
                    ));
                    body.push("}".to_string());
                }
            }
        }
        Ok(function(
            b,
            name,
            vec![format!("// {}", case.comment)],
            body,
        ))
    }

    fn replay_path(&self, req: &GenRequest) -> PathBuf {
        target_dir(req)
            .join("tests")
            .join(format!("{}_replay.rs", binding_stem(req.binding_file)))
    }

    fn render_replay(
        &self,
        b: &Binding,
        name: &str,
        plan: &ReplayPlan,
    ) -> Result<String, Untranslatable> {
        let vars = |vars: &[Var]| -> Result<Vec<String>, Untranslatable> {
            vars.iter()
                .map(|v| {
                    let value = init_expr(b, &v.value, &|l| lit(b, l))?;
                    let var = ident(&v.name);
                    Ok(match &v.value {
                        InitValue::Scalar(Lit::Int(_)) => format!("let {var}: i64 = {value};"),
                        _ => format!("let mut {var} = {value};"),
                    })
                })
                .collect()
        };
        let reads = |n: usize, reads: &[Read]| -> Result<Vec<String>, Untranslatable> {
            reads
                .iter()
                .map(|r| {
                    let value = replay_read(b, r, ident(&r.var));
                    let shown = match &r.ty {
                        ValueTy::Int => format!("(({value}) as i64).to_string()"),
                        ValueTy::Str => format!("format!(\"\\\"{{}}\\\"\", {value})"),
                        ValueTy::Enum(e) => {
                            let mut out = format!("{{ let v = {value}; ");
                            for v in &r.variants {
                                let l = enum_from_binding(b, Some(e), v)?;
                                out.push_str(&format!("if v == {l} {{ {} }} else ", quote(v)));
                            }
                            out + "{ \"unknown\" } }.to_string()"
                        }
                        _ => format!("({value}).to_string()"),
                    };
                    let path = quote(&r.path);
                    Ok(format!(
                        "intent_record(&[\"value\", \"{n}\", {path}, &{shown}]);"
                    ))
                })
                .collect()
        };
        let mut body = vars(&plan.objects)?;
        body.extend(reads(0, &plan.reads)?);
        body.push("intent_record(&[\"start\"]);".to_string());
        for s in &plan.steps {
            let outcome = |what: &str| {
                format!(
                    "intent_record(&[\"outcome\", \"{}\", {}]);",
                    s.n,
                    quote(what)
                )
            };
            body.push(format!("// {}. {}", s.n, s.comment));
            body.extend(vars(&s.vars)?);
            if let Some(c) = &s.call {
                let call = replay_call(b, c, &ident);
                match c.reject {
                    None => {
                        body.push(format!("{call};"));
                        body.push(outcome("applied"));
                    }
                    Some(RejectSignal::Err { pattern }) => {
                        body.push(format!("let result = {call};"));
                        body.push(format!("if matches!(result, Err({pattern})) {{"));
                        body.push(format!("    {}", outcome("rejected")));
                        body.push("} else if result.is_err() {".to_string());
                        let other = "an error other than the rejection";
                        body.push(format!("    {}", outcome(other)));
                        body.push(format!("    {}", fail(quote(other))));
                        body.push("} else {".to_string());
                        body.push(format!("    {}", outcome("applied")));
                        body.push("}".to_string());
                    }
                    Some(other) => {
                        return Err(Untranslatable::new(format!(
                            "reject_signal of the `{}` adapter",
                            other.adapter()
                        )))
                    }
                }
            }
            body.extend(reads(s.n, &plan.reads)?);
            body.extend(reads(s.n, &s.reads)?);
        }
        body.push("intent_record(&[\"end\"]);".to_string());
        Ok(function(b, name, vec!["// replay".to_string()], body))
    }

    fn file(&self, req: &GenRequest, cases: &str) -> Result<String, GenError> {
        let mut helpers = format!(
            "/// What happened; `intent` reads it instead of guessing from messages.\n\
             fn intent_record(fields: &[&str]) {{\n    \
             use std::io::Write;\n    \
             let Some(path) = std::env::var_os({}) else {{ return }};\n    \
             let file = std::fs::OpenOptions::new().create(true).append(true).open(path);\n    \
             if let Ok(mut f) = file {{\n        \
             let line = fields.join(\"\\t\").replace('\\n', \"\\\\n\");\n        \
             let _ = f.write_all((line + \"\\n\").as_bytes());\n    \
             }}\n}}\n\n",
            quote(RECORD_ENV)
        );
        if cases.contains("intent_violated(") {
            helpers.push_str(
                "fn intent_violated(test: &str, clause: &str, message: &str) -> String {\n    \
                 intent_record(&[\"violated\", test, clause, message]);\n    \
                 format!(\"clause {clause} violated: {message}\")\n}\n\n",
            );
        }
        Ok(format!(
            "// Generated by `intent accept gen` - DO NOT EDIT.\n\
             // Source:  {}\n\
             // Binding: {}\n\
             // Assertions are mechanical translations of requirement clauses;\n\
             // each failure message carries the stable clause ID it checks.\n\
             #![allow(unused, non_snake_case, clippy::all)]\n\n\
             {helpers}{cases}",
            req.intent_file.display(),
            req.binding_file.display()
        ))
    }

    fn run(&self, run: &RunRequest) -> Result<Vec<TestResult>, RunError> {
        let tests_dir = super::dir_of(run.test_file);
        let crate_dir = super::dir_of(tests_dir);
        let target = run
            .test_file
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let output = Command::new("cargo")
            .arg("test")
            .arg("--color")
            .arg("never")
            .arg("--manifest-path")
            .arg(crate_dir.join("Cargo.toml"))
            .arg("--test")
            .arg(&target)
            .arg("--")
            .arg("--color")
            .arg("never")
            .env(RECORD_ENV, run.record)
            .output()
            .map_err(|source| RunError::Spawn {
                program: "cargo",
                source,
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !stdout.lines().any(|l| l.starts_with("running ")) {
            return Err(RunError::Infra {
                program: "cargo test",
                code: output.status.code(),
                output: format!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr)),
            });
        }
        let mut results = parse_libtest(&stdout);
        for r in &mut results {
            r.location = r.location.take().map(|l| shown_location(crate_dir, &l));
        }
        Ok(results)
    }
}

/// Results from libtest's human output: `test <name> ... ok|FAILED`, with
/// the panic message of each failure from its `---- <name> stdout ----`
/// section.
pub(crate) fn parse_libtest(stdout: &str) -> Vec<TestResult> {
    let mut messages: BTreeMap<&str, (String, Option<String>)> = BTreeMap::new();
    let mut lines = stdout.lines().peekable();
    while let Some(line) = lines.next() {
        let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        else {
            continue;
        };
        let mut section = Vec::new();
        while let Some(next) = lines.peek() {
            if next.starts_with("---- ") || *next == "failures:" {
                break;
            }
            section.push(*next);
            lines.next();
        }
        let after_panic: Vec<&str> = section
            .iter()
            .skip_while(|l| !l.contains("panicked at"))
            .skip(1)
            .map(|l| l.trim())
            .filter(|l| !l.is_empty() && !l.starts_with("note: "))
            .collect();
        let message = after_panic
            .iter()
            .find(|l| l.starts_with("clause "))
            .or_else(|| after_panic.first())
            .map_or_else(|| "test failed".to_string(), |l| l.to_string());
        // The test reports what it noticed itself from one place, which says
        // nothing about where it went wrong.
        let location = section
            .iter()
            .filter(|_| ![UNDECLARED_ERROR, REJECTED_VALID].contains(&message.as_str()))
            .find_map(|l| l.split_once("panicked at "))
            .map(|(_, at)| at.trim_end_matches(':').to_string());
        messages.insert(name, (message, location));
    }
    stdout
        .lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("test ")?;
            let (name, status) = rest.rsplit_once(" ... ")?;
            let (failure, location) = match status {
                "ok" => (None, None),
                "FAILED" => match messages.remove(name) {
                    Some((message, location)) => (Some(message), location),
                    None => (Some("test failed".to_string()), None),
                },
                "ignored" => (Some("test ignored".to_string()), None),
                _ => return None,
            };
            Some(TestResult {
                name: name.to_string(),
                failure,
                location,
                ..TestResult::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn libtest_failures_carry_the_clause_message() {
        let stdout = "
running 3 tests
test accept_A__happy ... FAILED
test accept_A__other ... ok
test accept_A__boom ... FAILED

failures:

---- accept_A__happy stdout ----

thread 'accept_A__happy' panicked at tests/t_acceptance.rs:40:9:
clause A/debit violated: (x' == x - 1)
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace

---- accept_A__boom stdout ----

thread 'accept_A__boom' panicked at src/lib.rs:3:5:
not yet implemented

failures:
    accept_A__happy
    accept_A__boom

test result: FAILED. 1 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out
";
        let results: Vec<(String, Option<String>)> = parse_libtest(stdout)
            .into_iter()
            .map(|r| (r.name, r.failure))
            .collect();
        assert_eq!(
            results,
            vec![
                (
                    "accept_A__happy".to_string(),
                    Some("clause A/debit violated: (x' == x - 1)".to_string())
                ),
                ("accept_A__other".to_string(), None),
                (
                    "accept_A__boom".to_string(),
                    Some("not yet implemented".to_string())
                ),
            ]
        );
    }
}
