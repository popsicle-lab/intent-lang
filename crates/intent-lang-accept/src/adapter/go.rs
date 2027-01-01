//! `go-test`: one `TestAccept_*` function per case in
//! `<package>/<binding>_acceptance_test.go` (same package, so unexported
//! wiring is reachable), run with `go test -json`.
//!
//! Every intent `Int` is an `int64` in the generated code: parameters are
//! declared `int64` and integer reads are converted, so clause arithmetic
//! type-checks whatever integer type the implementation uses.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use intent_lang_syntax::ast::BinOp;
use serde::Deserialize;

use super::{
    binding_stem, call_expr, enum_from_binding, indent, init_expr, quote, read_expr, replay_call,
    replay_read, snapshot_var, target_dir, CaseCx, Lang, RunError, RunRequest, RECORD_ENV,
    REJECTED_VALID, UNDECLARED_ERROR,
};
use crate::binding::{fill_template, Binding, RejectSignal};
use crate::codegen::{
    Case, Expect, GenError, GenRequest, InitValue, Lit, TExpr, Untranslatable, ValueTy,
};
use crate::replay::{Read, ReplayPlan, Var};
use crate::report::{Stage, TestResult};

pub(crate) struct Go;

fn ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "break",
        "case",
        "chan",
        "const",
        "continue",
        "default",
        "defer",
        "else",
        "fallthrough",
        "for",
        "func",
        "go",
        "goto",
        "if",
        "import",
        "interface",
        "map",
        "package",
        "range",
        "return",
        "select",
        "struct",
        "switch",
        "type",
        "var",
        "t",
        "world",
        "err",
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
            "a `{ty}` value has no literal form in go-test; give it in an example"
        ))),
    }
}

/// `ite` helper of this file; suffixed so two generated files in one
/// package do not redeclare it.
fn ite_name(stem: &str) -> String {
    format!("intentAcceptIte_{stem}")
}

/// Like [`ite_name`].
fn record_name(stem: &str) -> String {
    format!("intentReplayRecord_{stem}")
}

/// The helpers of an acceptance test file and the test they speak for; named
/// like [`ite_name`].
struct Recorder<'a> {
    stem: &'a str,
    test: &'a str,
}

impl Recorder<'_> {
    fn record(&self, event: &str, fields: &str) -> String {
        format!(
            "intentAcceptRecord_{}(\"{event}\", {}{fields})",
            self.stem,
            quote(self.test)
        )
    }

    fn at(&self, stage: Stage) -> String {
        self.record("at", &format!(", \"{}\"", stage.as_str()))
    }

    /// Ends the test.
    fn violated(&self, clause_id: &str, message: &str) -> String {
        format!(
            "intentAcceptViolated_{}(t, {}, {}, {})",
            self.stem,
            quote(self.test),
            quote(clause_id),
            quote(message)
        )
    }
}

fn expr(binding: &Binding, ite: &str, e: &TExpr) -> Result<String, Untranslatable> {
    let rec = |x: &TExpr| expr(binding, ite, x);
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
                // Go truncates where SMT `div`/`mod` are euclidean; they
                // agree for non-negative operands.
                BinOp::Div => "/",
                BinOp::Mod => "%",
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
        TExpr::Ite(c, t, el) => format!("{ite}({}, {}, {})", rec(c)?, rec(t)?, rec(el)?),
    })
}

fn snapshot(cx: &CaseCx, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    for p in cx.paths {
        let var = snapshot_var(prefix, &p.path);
        let read = read_expr(cx, p, ident(p.param));
        out.push(match p.ty {
            ValueTy::Int => format!("{var} := int64({read})"),
            _ => format!("{var} := {read}"),
        });
        out.push(format!("_ = {var}"));
    }
    out
}

/// `guard` runs first in the teardown.
fn fixture(b: &Binding, guard: Option<&str>) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(f) = &b.fixture {
        lines.push(format!("world := {}", f.setup));
        lines.push("_ = world".to_string());
        if let Some(teardown) = &f.teardown {
            let td = fill_template(teardown, &BTreeMap::from([("world", "world".to_string())]));
            lines.push("t.Cleanup(func() {".to_string());
            lines.extend(guard.map(|g| format!("\t{g}")));
            lines.push(format!("\t{td}"));
            lines.push("})".to_string());
        }
    }
    lines
}

impl Lang for Go {
    fn test_name(&self, base: &str) -> String {
        format!("TestAccept_{base}")
    }

    fn test_path(&self, req: &GenRequest) -> PathBuf {
        target_dir(req).join(format!(
            "{}_acceptance_test.go",
            binding_stem(req.binding_file)
        ))
    }

    fn render_case(&self, cx: &CaseCx, name: &str, case: &Case) -> Result<String, Untranslatable> {
        let b = cx.binding;
        let stem = binding_stem(Path::new(&b.meta.intent_file));
        let ite = ite_name(&stem);
        let r = Recorder {
            stem: &stem,
            test: name,
        };
        let guard = format!("defer intentAcceptPanic_{stem}(t, {})", quote(name));
        let mut lines = vec![format!("// {}", case.comment), guard.clone()];
        if b.fixture.is_some() {
            lines.push(r.at(Stage::Setup));
        }
        lines.extend(fixture(b, Some(&guard)));
        lines.push(r.at(Stage::Construct));
        for init in &case.inits {
            let value = init_expr(b, &init.value, &|l| lit(b, l))?;
            let var = ident(init.param);
            lines.push(match &init.value {
                InitValue::Scalar(Lit::Int(_)) => format!("{var} := int64({value})"),
                _ => format!("{var} := {value}"),
            });
            lines.push(format!("_ = {var}"));
        }
        lines.push(r.at(Stage::ReadBefore));
        lines.extend(snapshot(cx, "pre"));
        lines.push(r.at(Stage::Call));
        let call = call_expr(cx, &ident);
        let undeclared = |lines: &mut Vec<String>, target: &str| {
            lines.push(format!("intentRejected := errors.Is(err, {target})"));
            lines.push("if err != nil && !intentRejected {".to_string());
            lines.push(format!(
                "\tt.Fatal({}, err)",
                quote(&format!("{UNDECLARED_ERROR}:"))
            ));
            lines.push("}".to_string());
        };
        match &case.expect {
            Expect::Apply(checks) => {
                let rejects = match &cx.op.reject {
                    Some(RejectSignal::ErrorsIs { target }) => {
                        lines.push(format!("err := {call}"));
                        undeclared(&mut lines, target);
                        lines.push("if intentRejected {".to_string());
                        lines.push(format!("\t{}", r.record("rejected", "")));
                        lines.push("}".to_string());
                        true
                    }
                    _ => {
                        lines.push(call);
                        false
                    }
                };
                lines.push(r.at(Stage::ReadAfter));
                lines.extend(snapshot(cx, "post"));
                lines.push(r.at(Stage::Check));
                for o in &case.observations {
                    let fields = format!(
                        ", {}, \"{}\", {ite}({}, \"1\", \"0\")",
                        quote(&o.clause_id),
                        o.branch,
                        expr(b, &ite, &o.expr)?
                    );
                    lines.push(r.record("held", &fields));
                }
                for c in checks {
                    lines.push(format!("if !{} {{", expr(b, &ite, &c.expr)?));
                    lines.push(format!("\t{}", r.violated(&c.clause_id, &c.message)));
                    lines.push("}".to_string());
                }
                if rejects {
                    lines.push("if intentRejected {".to_string());
                    lines.push(format!("\t{}", r.at(Stage::Call)));
                    lines.push(format!(
                        "\tt.Fatal({}, err)",
                        quote(&format!("{REJECTED_VALID}:"))
                    ));
                    lines.push("}".to_string());
                }
            }
            Expect::Reject { clause_id } => {
                let Some(RejectSignal::ErrorsIs { target }) = &cx.op.reject else {
                    return Err(Untranslatable::new(
                        "reject_signal of another adapter".to_string(),
                    ));
                };
                lines.push(format!("err := {call}"));
                undeclared(&mut lines, target);
                lines.push("if !intentRejected {".to_string());
                lines.push(format!(
                    "\t{}",
                    r.violated(clause_id, "operation must be rejected, but it went through")
                ));
                lines.push("}".to_string());
                lines.push(r.at(Stage::ReadAfter));
                lines.extend(snapshot(cx, "post"));
                lines.push(r.at(Stage::Check));
                for p in cx.paths {
                    lines.push(format!(
                        "if {} != {} {{",
                        snapshot_var("post", &p.path),
                        snapshot_var("pre", &p.path)
                    ));
                    lines.push(format!(
                        "\t{}",
                        r.violated(clause_id, "rejected operation must leave state unchanged")
                    ));
                    lines.push("}".to_string());
                }
            }
        }
        lines.push(r.at(Stage::Teardown));
        Ok(format!(
            "func {name}(t *testing.T) {{\n{}}}\n\n",
            indent(&lines, 1, "\t")
        ))
    }

    fn replay_path(&self, req: &GenRequest) -> PathBuf {
        target_dir(req).join(format!("{}_replay_test.go", binding_stem(req.binding_file)))
    }

    fn render_replay(
        &self,
        b: &Binding,
        name: &str,
        plan: &ReplayPlan,
    ) -> Result<String, Untranslatable> {
        let vars = |vars: &[Var]| -> Result<Vec<String>, Untranslatable> {
            let mut out = Vec::new();
            for v in vars {
                let value = init_expr(b, &v.value, &|l| lit(b, l))?;
                let var = ident(&v.name);
                out.push(match &v.value {
                    InitValue::Scalar(Lit::Int(_)) => format!("{var} := int64({value})"),
                    _ => format!("{var} := {value}"),
                });
                out.push(format!("_ = {var}"));
            }
            Ok(out)
        };
        let record = record_name(&binding_stem(Path::new(&b.meta.intent_file)));
        let reads = |n: usize, reads: &[Read]| -> Result<Vec<String>, Untranslatable> {
            let mut out = Vec::new();
            for r in reads {
                let value = replay_read(b, r, ident(&r.var));
                let line = |shown: &str| {
                    format!("{record}(\"value\", \"{n}\", {}, {shown})", quote(&r.path))
                };
                match &r.ty {
                    ValueTy::Str => {
                        out.push(line(&format!("fmt.Sprintf(\"\\\"%v\\\"\", {value})")));
                    }
                    ValueTy::Enum(e) => {
                        out.push(format!("switch v := {value}; v {{"));
                        for v in &r.variants {
                            out.push(format!("case {}:", enum_from_binding(b, Some(e), v)?));
                            out.push(format!("\t{}", line(&quote(v))));
                        }
                        out.push("default:".to_string());
                        out.push(format!("\t{}", line("fmt.Sprint(v)")));
                        out.push("}".to_string());
                    }
                    _ => out.push(line(&format!("fmt.Sprint({value})"))),
                }
            }
            Ok(out)
        };
        let mut lines = fixture(b, None);
        lines.extend(vars(&plan.objects)?);
        lines.extend(reads(0, &plan.reads)?);
        lines.push(format!("{record}(\"start\")"));
        for s in &plan.steps {
            let outcome = |what: &str| format!("{record}(\"outcome\", \"{}\", {what})", s.n);
            lines.push(format!("// {}. {}", s.n, s.comment));
            lines.extend(vars(&s.vars)?);
            if let Some(c) = &s.call {
                let call = replay_call(b, c, &ident);
                match c.reject {
                    None => {
                        lines.push(call);
                        lines.push(outcome("\"applied\""));
                    }
                    Some(RejectSignal::ErrorsIs { target }) => {
                        lines.push(format!("if err := {call}; errors.Is(err, {target}) {{"));
                        lines.push(format!("\t{}", outcome("\"rejected\"")));
                        lines.push("} else if err != nil {".to_string());
                        lines.push(format!("\t{}", outcome("err.Error()")));
                        lines.push("\tt.Fatal(err)".to_string());
                        lines.push("} else {".to_string());
                        lines.push(format!("\t{}", outcome("\"applied\"")));
                        lines.push("}".to_string());
                    }
                    Some(other) => {
                        return Err(Untranslatable::new(format!(
                            "reject_signal of the `{}` adapter",
                            other.adapter()
                        )))
                    }
                }
            }
            lines.extend(reads(s.n, &plan.reads)?);
            lines.extend(reads(s.n, &s.reads)?);
        }
        lines.push(format!("{record}(\"end\")"));
        Ok(format!(
            "func {name}(t *testing.T) {{\n{}}}\n\n",
            indent(&lines, 1, "\t")
        ))
    }

    fn file(&self, req: &GenRequest, cases: &str) -> Result<String, GenError> {
        let dir = target_dir(req);
        let package = package_name(&dir).ok_or(GenError::GoPackage { dir })?;
        let stem = binding_stem(Path::new(&req.binding.meta.intent_file));
        let record = record_name(&stem);
        if cases.contains(&record) {
            // Stands next to the acceptance tests, so it repeats none of
            // their helpers.
            return Ok(format!(
                "// Code generated by `intent replay`. DO NOT EDIT.\n\n\
                 package {package}\n\n\
                 import (\n\t\"errors\"\n\t\"fmt\"\n\t\"os\"\n\t\"strings\"\n\t\"testing\"\n)\n\n\
                 var _ = errors.Is\nvar _ = fmt.Sprint\n\n\
                 // {record} writes down what the replay saw; `intent replay` reads it.\n\
                 func {record}(fields ...string) {{\n\
                 \tpath := os.Getenv({})\n\
                 \tif path == \"\" {{\n\t\treturn\n\t}}\n\
                 \tf, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)\n\
                 \tif err != nil {{\n\t\treturn\n\t}}\n\
                 \tdefer f.Close()\n\
                 \tline := strings.ReplaceAll(strings.Join(fields, \"\\t\"), \"\\n\", \"\\\\n\")\n\
                 \tf.WriteString(line + \"\\n\")\n}}\n\n{cases}",
                quote(RECORD_ENV)
            ));
        }
        let ite = ite_name(&stem);
        let helpers = GO_HELPERS
            .replace("STEM", &stem)
            .replace("ENV", &quote(RECORD_ENV));
        Ok(format!(
            "// Code generated by `intent accept gen`. DO NOT EDIT.\n\
             // Source:  {}\n\
             // Binding: {}\n\
             // Assertions are mechanical translations of requirement clauses;\n\
             // each failure message carries the stable clause ID it checks.\n\n\
             package {package}\n\n\
             import (\n\t\"errors\"\n\t\"os\"\n\t\"runtime\"\n\t\"strconv\"\n\t\"strings\"\n\t\"testing\"\n)\n\n\
             var _ = errors.Is\n\n\
             func {ite}[T any](c bool, a, b T) T {{\n\tif c {{\n\t\treturn a\n\t}}\n\treturn b\n}}\n\n\
             {helpers}{cases}",
            req.intent_file.display(),
            req.binding_file.display()
        ))
    }

    fn run(&self, run: &RunRequest) -> Result<Vec<TestResult>, RunError> {
        let dir = super::dir_of(run.test_file);
        if run.test_names.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("^({})$", run.test_names.join("|"));
        let output = Command::new("go")
            .args(["test", "-json", "-count=1", "-run", &pattern, "."])
            .current_dir(dir)
            .env(RECORD_ENV, run.record)
            .output()
            .map_err(|source| RunError::Spawn {
                program: "go",
                source,
            })?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let results = parse_go_test_json(&stdout);
        if results.is_empty() && !output.status.success() {
            return Err(RunError::Infra {
                program: "go test",
                code: output.status.code(),
                output: format!("{stdout}\n{}", String::from_utf8_lossy(&output.stderr)),
            });
        }
        Ok(results)
    }
}

/// A panic ends its own test only, so the others still get their results.
const GO_HELPERS: &str = r#"// intentAcceptRecord_STEM writes down what happened; `intent accept run` reads
// it instead of guessing from messages.
func intentAcceptRecord_STEM(fields ...string) {
	path := os.Getenv(ENV)
	if path == "" {
		return
	}
	f, err := os.OpenFile(path, os.O_APPEND|os.O_CREATE|os.O_WRONLY, 0o644)
	if err != nil {
		return
	}
	defer f.Close()
	f.WriteString(strings.ReplaceAll(strings.Join(fields, "\t"), "\n", "\\n") + "\n")
}

func intentAcceptViolated_STEM(t *testing.T, test, clause, message string) {
	t.Helper()
	intentAcceptRecord_STEM("violated", test, clause, message)
	t.Fatalf("clause %s violated: %s", clause, message)
}

func intentAcceptPanic_STEM(t *testing.T, test string) {
	r := recover()
	if r == nil {
		return
	}
	pcs := make([]uintptr, 64)
	frames := runtime.CallersFrames(pcs[:runtime.Callers(2, pcs)])
	for more := true; more; {
		var f runtime.Frame
		f, more = frames.Next()
		if !strings.HasPrefix(f.Function, "runtime.") {
			intentAcceptRecord_STEM("panic", test, f.File+":"+strconv.Itoa(f.Line))
			break
		}
	}
	t.Errorf("panic: %v", r)
}

"#;

/// The `package` clause of the first non-test `.go` file in `dir`, by
/// file name.
fn package_name(dir: &Path) -> Option<String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            name.ends_with(".go") && !name.ends_with("_test.go")
        })
        .collect();
    files.sort();
    files.iter().find_map(|f| {
        let text = std::fs::read_to_string(f).ok()?;
        text.lines().find_map(|l| {
            let name = l.trim().strip_prefix("package ")?;
            Some(name.split_whitespace().next()?.to_string())
        })
    })
}

#[derive(Deserialize)]
struct GoEvent {
    #[serde(rename = "Action")]
    action: String,
    #[serde(rename = "Test", default)]
    test: Option<String>,
    #[serde(rename = "Output", default)]
    output: Option<String>,
}

/// Test results from `go test -json`. A failed test's message is its first
/// output line naming a clause, else its first `file:line:` message.
pub(crate) fn parse_go_test_json(stdout: &str) -> Vec<TestResult> {
    let mut outputs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut results = Vec::new();
    for line in stdout.lines() {
        // Non-JSON lines are build chatter before the first event.
        let Ok(ev) = serde_json::from_str::<GoEvent>(line) else {
            continue;
        };
        let Some(test) = ev.test else {
            continue;
        };
        match ev.action.as_str() {
            "output" => outputs
                .entry(test)
                .or_default()
                .extend(ev.output.map(|o| o.trim().to_string())),
            "pass" => results.push(TestResult {
                name: test,
                ..TestResult::default()
            }),
            "fail" | "skip" => {
                let lines = outputs.remove(&test).unwrap_or_default();
                let failure = lines
                    .iter()
                    .filter_map(|l| strip_location(l))
                    .find(|m| m.starts_with("clause "))
                    .or_else(|| lines.iter().find_map(|l| strip_location(l)))
                    .or_else(|| {
                        let panic = lines.iter().find(|l| l.starts_with("panic: "));
                        panic.map(String::as_str)
                    })
                    .map_or_else(
                        || {
                            format!(
                                "test {}",
                                if ev.action == "skip" {
                                    "skipped"
                                } else {
                                    "failed"
                                }
                            )
                        },
                        str::to_string,
                    );
                results.push(TestResult {
                    name: test,
                    failure: Some(failure),
                    ..TestResult::default()
                });
            }
            _ => {}
        }
    }
    results
}

/// `x_test.go:12: clause A/b violated: …` → `clause A/b violated: …`.
fn strip_location(line: &str) -> Option<&str> {
    let (loc, msg) = line.split_once(": ")?;
    let (file, lineno) = loc.rsplit_once(':')?;
    (file.ends_with(".go") && lineno.chars().all(|c| c.is_ascii_digit())).then_some(msg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn go_test_json_failures_carry_the_clause_message() {
        let stdout = r#"{"Action":"run","Test":"TestAccept_A__happy"}
{"Action":"output","Test":"TestAccept_A__happy","Output":"=== RUN   TestAccept_A__happy\n"}
{"Action":"output","Test":"TestAccept_A__happy","Output":"    t_test.go:40: clause A/debit violated: (x' == x - 1)\n"}
{"Action":"output","Test":"TestAccept_A__happy","Output":"--- FAIL: TestAccept_A__happy (0.00s)\n"}
{"Action":"fail","Test":"TestAccept_A__happy","Elapsed":0}
{"Action":"pass","Test":"TestAccept_A__other","Elapsed":0}
{"Action":"output","Test":"TestAccept_A__panic","Output":"    t_test.go:9: operation returned an error for a valid input: boom\n"}
{"Action":"fail","Test":"TestAccept_A__panic","Elapsed":0}
{"Action":"fail","Elapsed":0}
"#;
        let results: Vec<(String, Option<String>)> = parse_go_test_json(stdout)
            .into_iter()
            .map(|r| (r.name, r.failure))
            .collect();
        assert_eq!(
            results,
            vec![
                (
                    "TestAccept_A__happy".to_string(),
                    Some("clause A/debit violated: (x' == x - 1)".to_string())
                ),
                ("TestAccept_A__other".to_string(), None),
                (
                    "TestAccept_A__panic".to_string(),
                    Some("operation returned an error for a valid input: boom".to_string())
                ),
            ]
        );
    }
}
