//! `python-pytest`: one `test_*` function per case in
//! `<out>/test_acceptance.py`, run with pytest and read back from JUnit XML.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use intent_lang_syntax::ast::BinOp;

use super::{
    call_expr, canonical_dir, indent, init_expr, quote, read_expr, replay_call, replay_read,
    violation, CaseCx, Lang, RunError, RunRequest, OBSERVED_ENV,
};
use crate::binding::{fill_template, Binding, RejectSignal};
use crate::codegen::{Case, Expect, GenError, GenRequest, Lit, TExpr, Untranslatable, ValueTy};
use crate::replay::{Read, ReplayPlan, Var};
use crate::report::{parse_junit, Outcome, TestResult};

pub(crate) struct Python;

/// A requirement parameter name may collide with a Python hard keyword
/// (e.g. `from` in `TransferTicket`); emit a safe local identifier so the
/// generated test is valid Python. Dict keys / clause paths are unaffected.
fn ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
        "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
        "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return",
        "try", "while", "with", "yield",
    ];
    if KEYWORDS.contains(&name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

fn lit(binding: &Binding, l: &Lit) -> Result<String, Untranslatable> {
    Ok(match l {
        Lit::Int(v) => v.to_string(),
        Lit::Bool(true) => "True".to_string(),
        Lit::Bool(false) => "False".to_string(),
        Lit::Str(s) => quote(s),
        // Without an `enums` entry a variant is its name as a string.
        Lit::Enum { ty, variant } => match ty.as_deref().and_then(|t| binding.enums.get(t)) {
            Some(eb) => fill_template(&eb.variant, &BTreeMap::from([("variant", variant.clone())])),
            None => quote(variant),
        },
        Lit::Absent(_) => "None".to_string(),
    })
}

fn expr(binding: &Binding, e: &TExpr) -> Result<String, Untranslatable> {
    let rec = |x: &TExpr| expr(binding, x);
    Ok(match e {
        TExpr::Lit(l) => lit(binding, l)?,
        TExpr::Param(p) => ident(p),
        TExpr::Pre(path) => format!("pre[{}]", quote(path)),
        TExpr::Post(path) => format!("post[{}]", quote(path)),
        TExpr::Bin(l, op, r) => {
            let (l, r) = (rec(l)?, rec(r)?);
            match op {
                BinOp::Add => format!("({l} + {r})"),
                BinOp::Sub => format!("({l} - {r})"),
                BinOp::Mul => format!("({l} * {r})"),
                // SMT `div` is euclidean; Python `//` floors. They agree
                // for non-negative operands, which covers our Int models.
                BinOp::Div => format!("({l} // {r})"),
                BinOp::Mod => format!("({l} % {r})"),
                BinOp::Eq => format!("({l} == {r})"),
                BinOp::Neq => format!("({l} != {r})"),
                BinOp::Lt => format!("({l} < {r})"),
                BinOp::Le => format!("({l} <= {r})"),
                BinOp::Gt => format!("({l} > {r})"),
                BinOp::Ge => format!("({l} >= {r})"),
                BinOp::And => format!("({l} and {r})"),
                BinOp::Or => format!("({l} or {r})"),
                BinOp::Implies => format!("((not {l}) or {r})"),
            }
        }
        TExpr::Not(o) => format!("(not {})", rec(o)?),
        TExpr::Neg(o) => format!("(-{})", rec(o)?),
        TExpr::Ite(c, t, el) => format!("({} if {} else {})", rec(t)?, rec(c)?, rec(el)?),
    })
}

fn snapshot(cx: &CaseCx, var: &str) -> Vec<String> {
    if cx.paths.is_empty() {
        return vec![format!("{var} = {{}}")];
    }
    let mut out = vec![format!("{var} = {{")];
    for p in cx.paths {
        out.push(format!(
            "    {}: {},",
            quote(&p.path),
            read_expr(cx, p, ident(p.param))
        ));
    }
    out.push("}".to_string());
    out
}

/// The test function `name`: `lines`, then the fixture around `body`.
fn function(b: &Binding, name: &str, mut lines: Vec<String>, body: Vec<String>) -> String {
    match &b.fixture {
        None => lines.extend(body),
        Some(f) => {
            lines.push(format!("world = {}", f.setup));
            match &f.teardown {
                None => lines.extend(body),
                Some(teardown) => {
                    lines.push("try:".to_string());
                    lines.extend(body.into_iter().map(|l| format!("    {l}")));
                    lines.push("finally:".to_string());
                    lines.push(format!(
                        "    {}",
                        fill_template(teardown, &BTreeMap::from([("world", "world".to_string())]))
                    ));
                }
            }
        }
    }
    let is_async = b.fixture.as_ref().is_some_and(|f| f.is_async);
    if is_async {
        format!(
            "def {name}():\n    async def case():\n{}    asyncio.run(case())\n\n\n",
            indent(&lines, 2, "    ")
        )
    } else {
        format!("def {name}():\n{}\n\n", indent(&lines, 1, "    "))
    }
}

impl Lang for Python {
    fn test_name(&self, base: &str) -> String {
        format!("test_{base}")
    }

    fn test_path(&self, req: &GenRequest) -> PathBuf {
        req.out_dir.join("test_acceptance.py")
    }

    fn render_case(&self, cx: &CaseCx, name: &str, case: &Case) -> Result<String, Untranslatable> {
        let b = cx.binding;
        let mut body = Vec::new();
        for init in &case.inits {
            let value = init_expr(b, &init.value, &|l| lit(b, l))?;
            body.push(format!("{} = {value}", ident(init.param)));
        }
        body.extend(snapshot(cx, "pre"));
        let call = call_expr(cx, &ident);
        match &case.expect {
            Expect::Apply(checks) => {
                body.push(call);
                body.extend(snapshot(cx, "post"));
                for o in &case.observations {
                    body.push(format!(
                        "intent_observe({}, {}, {}, {})",
                        quote(name),
                        quote(&o.clause_id),
                        o.branch,
                        expr(b, &o.expr)?
                    ));
                }
                for c in checks {
                    body.push(format!(
                        "assert {}, {}",
                        expr(b, &c.expr)?,
                        violation(&c.clause_id, &c.message)
                    ));
                }
            }
            Expect::Reject { clause_id, signal } => {
                match signal {
                    RejectSignal::Raises { error_type } => {
                        body.push(format!("with pytest.raises({error_type}):"));
                        body.push(format!("    {call}"));
                    }
                    RejectSignal::ReturnsError { pattern } => {
                        body.push(format!("result = {call}"));
                        let check = fill_template(
                            pattern,
                            &BTreeMap::from([("result", "result".to_string())]),
                        );
                        body.push(format!(
                            "assert {check}, {}",
                            violation(clause_id, "operation must signal rejection")
                        ));
                    }
                    other => {
                        return Err(Untranslatable::new(format!(
                            "reject_signal of the `{}` adapter",
                            other.adapter()
                        )))
                    }
                }
                body.extend(snapshot(cx, "post"));
                body.push(format!(
                    "assert post == pre, {}",
                    violation(clause_id, "rejected operation must leave state unchanged")
                ));
            }
        }

        Ok(function(b, name, vec![format!("# {}", case.comment)], body))
    }

    fn replay_path(&self, req: &GenRequest) -> PathBuf {
        req.out_dir.join("test_replay.py")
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
                    Ok(format!("{} = {value}", ident(&v.name)))
                })
                .collect()
        };
        let reads = |n: usize, reads: &[Read]| -> Result<Vec<String>, Untranslatable> {
            reads
                .iter()
                .map(|r| {
                    let value = replay_read(b, r, ident(&r.var));
                    let shown = match &r.ty {
                        ValueTy::Enum(e) => {
                            let variants: Result<Vec<String>, _> = r
                                .variants
                                .iter()
                                .map(|v| {
                                    let l = Lit::Enum {
                                        ty: Some(e.clone()),
                                        variant: v.clone(),
                                    };
                                    Ok(format!("({}, {})", quote(v), lit(b, &l)?))
                                })
                                .collect();
                            format!("intent_variant({value}, [{}])", variants?.join(", "))
                        }
                        ValueTy::Str => format!("'\"' + str({value}) + '\"'"),
                        ValueTy::Bool => format!("str(bool({value})).lower()"),
                        _ => format!("str({value})"),
                    };
                    let path = quote(&r.path);
                    Ok(format!("intent_record(\"value\", {n}, {path}, {shown})"))
                })
                .collect()
        };
        let mut body = vars(&plan.objects)?;
        body.extend(reads(0, &plan.reads)?);
        for s in &plan.steps {
            body.push(format!("# {}. {}", s.n, s.comment));
            body.extend(vars(&s.vars)?);
            if let Some(c) = &s.call {
                let call = replay_call(b, c, &ident);
                body.push("outcome = \"applied\"".to_string());
                body.push("try:".to_string());
                match c.reject {
                    None => body.push(format!("    {call}")),
                    Some(RejectSignal::Raises { error_type }) => {
                        body.push("    try:".to_string());
                        body.push(format!("        {call}"));
                        body.push(format!("    except {error_type}:"));
                        body.push("        outcome = \"rejected\"".to_string());
                    }
                    Some(RejectSignal::ReturnsError { pattern }) => {
                        let result = BTreeMap::from([("result", "result".to_string())]);
                        body.push(format!("    result = {call}"));
                        body.push(format!("    if {}:", fill_template(pattern, &result)));
                        body.push("        outcome = \"rejected\"".to_string());
                    }
                    Some(other) => {
                        return Err(Untranslatable::new(format!(
                            "reject_signal of the `{}` adapter",
                            other.adapter()
                        )))
                    }
                }
                body.push("except Exception as e:".to_string());
                body.push(format!(
                    "    intent_record(\"outcome\", {}, f\"{{type(e).__name__}}: {{e}}\")",
                    s.n
                ));
                body.push("    raise".to_string());
                body.push(format!("intent_record(\"outcome\", {}, outcome)", s.n));
            }
            body.extend(reads(s.n, &plan.reads)?);
            body.extend(reads(s.n, &s.reads)?);
        }
        body.push("intent_record(\"end\")".to_string());
        Ok(function(b, name, vec!["# replay".to_string()], body))
    }

    fn file(&self, req: &GenRequest, cases: &str) -> Result<String, GenError> {
        // The wiring module usually sits next to the binding, so its
        // directory takes precedence over the requirements file's.
        let mut dirs = vec![
            canonical_dir(req.binding_file)?,
            canonical_dir(req.intent_file)?,
        ];
        dirs.dedup();
        let mut out = format!(
            "# Generated by `intent accept gen` — DO NOT EDIT.\n\
             # Source:  {}\n\
             # Binding: {}\n\
             # Assertions are mechanical translations of requirement clauses;\n\
             # each assert message carries the stable clause ID it checks.\n\
             import sys\n",
            req.intent_file.display(),
            req.binding_file.display()
        );
        // Each insert goes to index 0, so the first directory is inserted last.
        for dir in dirs.iter().rev() {
            out.push_str(&format!(
                "sys.path.insert(0, {})\n",
                quote(&dir.to_string_lossy())
            ));
        }
        if req.binding.fixture.as_ref().is_some_and(|f| f.is_async) {
            out.push_str("import asyncio\n");
        }
        out.push_str(&format!(
            "import pytest\nimport {}\n\n",
            req.binding.meta.target
        ));
        if cases.contains("intent_observe(") {
            out.push_str(&format!(
                "def intent_observe(test, clause, branch, held):\n    \
                 # Whether a rule's condition held; `intent accept run` reads it.\n    \
                 import os\n    \
                 path = os.environ.get({})\n    \
                 if path:\n        \
                 with open(path, \"a\", encoding=\"utf-8\") as f:\n            \
                 f.write(f\"{{test}}\\t{{clause}}\\t{{branch}}\\t{{int(bool(held))}}\\n\")\n\n\n",
                quote(OBSERVED_ENV)
            ));
        }
        if cases.contains("intent_record(") {
            out.push_str(&format!(
                "def intent_record(*fields):\n    \
                 # What the replay saw; `intent replay` reads it.\n    \
                 import os\n    \
                 path = os.environ.get({})\n    \
                 if path:\n        \
                 with open(path, \"a\", encoding=\"utf-8\") as f:\n            \
                 f.write(\"\\t\".join(str(x).replace(\"\\n\", \"\\\\n\") for x in fields) + \"\\n\")\n\n\n\
                 def intent_variant(value, variants):\n    \
                 return next((n for n, v in variants if v == value), repr(value))\n\n\n",
                quote(OBSERVED_ENV)
            ));
        }
        out.push_str(cases);
        Ok(out)
    }

    fn run(&self, run: &RunRequest) -> Result<Vec<TestResult>, RunError> {
        // pytest runs inside `out_dir`, so relative paths would resolve twice.
        let abs = |p: &std::path::Path| {
            p.canonicalize().map_err(|source| RunError::Resolve {
                path: p.to_path_buf(),
                source,
            })
        };
        let (test_file, out_dir) = (abs(run.test_file)?, abs(run.out_dir)?);
        let junit_path = out_dir.join("junit.xml");
        let output = Command::new("python3")
            .arg("-m")
            .arg("pytest")
            .arg(&test_file)
            .arg("-q")
            .arg("--no-header")
            .arg(format!("--junit-xml={}", junit_path.display()))
            .arg("-p")
            .arg("no:cacheprovider")
            .current_dir(&out_dir)
            .env(OBSERVED_ENV, run.observed)
            // Two files written within a second look alike to the cache.
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .output()
            .map_err(|source| RunError::Spawn {
                program: "python3",
                source,
            })?;
        // pytest exit codes: 0 ok, 1 failures, others = infra errors.
        let code = output.status.code();
        if !matches!(code, Some(0 | 1)) {
            return Err(RunError::Infra {
                program: "pytest",
                code,
                output: format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                ),
            });
        }
        let xml = std::fs::read_to_string(&junit_path).map_err(|source| RunError::ReadResults {
            path: junit_path.clone(),
            source,
        })?;
        Ok(parse_junit(&xml)
            .into_iter()
            .map(|c| TestResult {
                name: c.name,
                observed: Vec::new(),
                failure: match c.outcome {
                    Outcome::Passed => None,
                    // Same message as the other adapters report.
                    Outcome::Failed(m) => Some(match m.strip_prefix("AssertionError: ") {
                        Some(rest) => rest.to_string(),
                        None => m,
                    }),
                    Outcome::Skipped => Some("test skipped".to_string()),
                },
            })
            .collect())
    }
}
