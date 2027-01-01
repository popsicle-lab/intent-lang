//! `intent replay` (rfc-bounded-exploration D6): run a counterexample of
//! `intent explore` step by step against a real implementation.
//!
//! The generated program only records what it sees. Comparing with the trace
//! and judging the rule happen here, over recorded values: what the model
//! says is never used in place of an observation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use intent_lang_core::explore::{
    judge, Assigned, Counterexample, FindingKind, Scope, Step, StepKind,
};
use intent_lang_syntax::ast::*;
use serde::{Deserialize, Serialize};

use crate::adapter::{lang, RunError};
use crate::binding::{Binding, RejectSignal};
use crate::codegen::{GenError, GenRequest, InitValue, Lit, Model, Untranslatable, ValueTy};

/// The parts of an `intent.exploration` artifact a replay needs.
#[derive(Debug, Deserialize)]
pub struct Trace {
    pub kind: String,
    pub file: String,
    #[serde(default)]
    pub without: Vec<String>,
    pub fingerprint: String,
    pub config: String,
    /// Object → type.
    pub objects: BTreeMap<String, String>,
    pub properties: Vec<TraceProperty>,
    pub counterexamples: Vec<Counterexample>,
}

#[derive(Debug, Deserialize)]
pub struct TraceProperty {
    pub rule: String,
    pub scope: Scope,
}

// ── Plan ────────────────────────────────────────────────────────

/// A variable of the generated program.
pub(crate) struct Var<'a> {
    pub name: String,
    pub value: InitValue<'a>,
}

/// A field the program records.
pub(crate) struct Read {
    /// `device1.stopped`, `control#1.seq`.
    pub path: String,
    pub var: String,
    pub template: String,
    pub ty: ValueTy,
    /// For an enum: its variants, as the requirements declare them.
    pub variants: Vec<String>,
}

pub(crate) struct Call<'a> {
    pub template: &'a str,
    /// Parameter → variable.
    pub args: BTreeMap<String, String>,
    pub reject: Option<&'a RejectSignal>,
}

pub(crate) struct PlannedStep<'a> {
    pub n: usize,
    pub comment: String,
    /// Messages and inputs that come into being with this step.
    pub vars: Vec<Var<'a>>,
    /// None when the program does nothing: a message it never delivers.
    pub call: Option<Call<'a>>,
    /// Recorded after the call, besides every object.
    pub reads: Vec<Read>,
}

pub(crate) struct ReplayPlan<'a> {
    pub objects: Vec<Var<'a>>,
    pub reads: Vec<Read>,
    pub steps: Vec<PlannedStep<'a>>,
}

/// `control#1` → `control_1`.
fn variable(label: &str) -> String {
    crate::codegen::slug(label)
}

struct Planner<'a> {
    model: Model<'a>,
    binding: &'a Binding,
    intents: BTreeMap<&'a str, &'a IntentDecl>,
}

impl<'a> Planner<'a> {
    /// A struct built from `values` (`field` → raw value), defaults elsewhere.
    fn construct(
        &self,
        ty: &TypeExpr,
        values: &BTreeMap<&str, &str>,
    ) -> Result<InitValue<'a>, Untranslatable> {
        let Some((name, fields)) = self.model.struct_of(ty) else {
            let ty = self.model.value_ty(ty);
            return Ok(InitValue::Scalar(match values.get("") {
                Some(raw) => self.model.model_lit(raw, &ty)?,
                None => self.model.default_lit(&ty),
            }));
        };
        let bound = self
            .binding
            .types
            .get(name)
            .ok_or_else(|| Untranslatable::new(format!("no types.{name} binding")))?;
        if let Some(nested) = values.keys().find(|k| k.contains('.')) {
            return Err(Untranslatable::new(format!(
                "`{name}.{nested}` is inside a nested struct, which bindings do not construct"
            )));
        }
        let mut lits: Vec<(&'a str, Lit)> = Vec::new();
        for f in fields {
            let ty = self.model.value_ty(&f.ty);
            let lit = match values.get(f.name.as_str()) {
                Some(raw) => self.model.model_lit(raw, &ty)?,
                None => self.model.default_lit(&ty),
            };
            lits.push((f.name.as_str(), lit));
        }
        Ok(InitValue::Struct {
            construct: &bound.construct,
            fields: lits,
        })
    }

    /// The readable fields of `label`, an object or message of type `ty`.
    fn reads(&self, label: &str, ty: &TypeExpr) -> Vec<Read> {
        let Some((name, fields)) = self.model.struct_of(ty) else {
            return Vec::new();
        };
        fields
            .iter()
            .filter_map(|f| {
                let bound = self.binding.state.get(&format!("{name}.{}", f.name))?;
                let ty = self.model.value_ty(&f.ty);
                Some(Read {
                    path: format!("{label}.{}", f.name),
                    var: variable(label),
                    template: bound.read.clone(),
                    variants: self.model.declared_variants(&ty),
                    ty,
                })
            })
            .collect()
    }

    fn step(&self, s: &Step) -> Result<PlannedStep<'a>, Untranslatable> {
        let mut out = PlannedStep {
            n: s.n,
            comment: format!(
                "{} {}",
                s.operation.as_deref().unwrap_or_default(),
                s.message.as_ref().map_or("", |m| m.label.as_str())
            )
            .trim()
            .to_string(),
            vars: Vec::new(),
            call: None,
            reads: Vec::new(),
        };
        let channel = s.channel.clone().unwrap_or_default();
        let Some(name) = &s.operation else {
            let environment = self.binding.environment.as_ref();
            let template = match s.kind {
                StepKind::Drop => {
                    out.comment = format!("{}: never delivered", out.comment);
                    return Ok(out);
                }
                StepKind::Disconnect => environment.and_then(|e| e.disconnect.as_deref()),
                _ => environment.and_then(|e| e.reconnect.as_deref()),
            };
            let what = if s.kind == StepKind::Disconnect {
                "disconnect"
            } else {
                "reconnect"
            };
            out.comment = format!("{channel}: {what}");
            let Some(template) = template else {
                return Err(Untranslatable::new(format!(
                    "step {} needs a {what} of `{channel}`, and the binding has no \
                     environment.{what}",
                    s.n
                )));
            };
            out.vars.push(Var {
                name: "channel".to_string(),
                value: InitValue::Scalar(Lit::Str(channel)),
            });
            out.call = Some(Call {
                template,
                args: BTreeMap::from([("channel".to_string(), "channel".to_string())]),
                reject: None,
            });
            return Ok(out);
        };
        let intent = self.intents.get(name.as_str()).ok_or_else(|| {
            Untranslatable::new(format!("no intent `{name}` in the requirements"))
        })?;
        let op = self
            .binding
            .ops
            .get(name)
            .ok_or_else(|| Untranslatable::new(format!("no ops.{name} binding")))?;
        let mut args = BTreeMap::new();
        for p in &intent.params {
            let label = s.objects.get(&p.name);
            let sent = s.sent.as_ref().filter(|m| Some(&m.label) == label);
            match label {
                Some(l) => {
                    args.insert(p.name.clone(), variable(l));
                }
                None => {
                    let var = format!("step{}_{}", s.n, p.name);
                    let mut values = BTreeMap::new();
                    for a in &s.inputs {
                        if a.path == p.name {
                            values.insert("", a.value.as_str());
                        } else if let Some(field) = a
                            .path
                            .strip_prefix(&p.name)
                            .and_then(|f| f.strip_prefix('.'))
                        {
                            values.insert(field, a.value.as_str());
                        }
                    }
                    out.vars.push(Var {
                        name: var.clone(),
                        value: self.construct(&p.ty, &values)?,
                    });
                    args.insert(p.name.clone(), var);
                }
            }
            if let Some(m) = sent {
                // The operation fills it in.
                out.vars.push(Var {
                    name: variable(&m.label),
                    value: self.construct(&p.ty, &BTreeMap::new())?,
                });
                out.reads = self.reads(&m.label, &p.ty);
            }
        }
        out.call = Some(Call {
            template: &op.call,
            args,
            reject: op.reject.as_ref(),
        });
        Ok(out)
    }
}

fn plan<'a>(
    prog: &'a Program,
    binding: &'a Binding,
    objects: &BTreeMap<String, String>,
    c: &Counterexample,
) -> Result<ReplayPlan<'a>, Untranslatable> {
    let planner = Planner {
        model: Model::new(prog),
        binding,
        intents: prog
            .declarations
            .iter()
            .filter_map(|d| match &d.node {
                Declaration::Intent(i) => Some((i.name.as_str(), i)),
                _ => None,
            })
            .collect(),
    };
    let mut out = ReplayPlan {
        objects: Vec::new(),
        reads: Vec::new(),
        steps: Vec::new(),
    };
    for (name, ty) in objects {
        let ty = TypeExpr::Named(ty.clone());
        let values: BTreeMap<&str, &str> = c
            .initial
            .iter()
            .filter_map(|a| {
                let field = a.path.strip_prefix(name.as_str())?.strip_prefix('.')?;
                Some((field, a.value.as_str()))
            })
            .collect();
        out.objects.push(Var {
            name: variable(name),
            value: planner.construct(&ty, &values)?,
        });
        out.reads.extend(planner.reads(name, &ty));
    }
    for s in &c.steps {
        out.steps.push(planner.step(s)?);
    }
    Ok(out)
}

// ── Report ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct ReplayReport {
    pub rule: String,
    pub verdict: Verdict,
    /// Why there is no answer.
    pub reason: Option<String>,
    /// The rule, judged on the recorded values.
    pub holds: Option<bool>,
    /// The step after which it did not hold.
    pub violated_at: Option<usize>,
    /// Where the implementation first did something else than the trace.
    pub first_divergence: Option<Divergence>,
    /// Fields the binding cannot read; they are not compared.
    pub unobserved: Vec<String>,
    /// Every readable field at the start.
    pub initial: Vec<Assigned>,
    pub steps: Vec<ObservedStep>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    /// The implementation breaks the rule along this trace.
    Reproduced,
    /// It went through every step and the rule held.
    NotReproduced,
    /// The trace cannot be run or judged with this binding.
    Unsupported,
    /// The implementation stopped before the end.
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Divergence {
    pub step: usize,
    /// A field, or `outcome` for applied / rejected.
    pub path: String,
    pub expected: String,
    pub observed: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservedStep {
    pub n: usize,
    pub kind: StepKind,
    pub operation: Option<String>,
    pub expected_outcome: Option<Outcome>,
    pub observed_outcome: Option<Outcome>,
    /// Every readable field after the step.
    pub observed: Vec<Assigned>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Applied,
    Rejected,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Outcome::Applied => "applied",
            Outcome::Rejected => "rejected",
        }
    }
}

#[derive(Debug)]
pub enum ReplayError {
    Gen(GenError),
    Write(PathBuf, std::io::Error),
    Run(RunError),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReplayError::Gen(e) => write!(f, "{e}"),
            ReplayError::Write(p, e) => write!(f, "cannot write {}: {e}", p.display()),
            ReplayError::Run(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// What the program recorded: step → outcome, and (step, path) → value. Step
/// 0 is the start.
#[derive(Default)]
struct Recorded {
    outcomes: BTreeMap<usize, Result<Outcome, String>>,
    values: BTreeMap<usize, BTreeMap<String, String>>,
    started: bool,
    ended: bool,
}

/// Lines `start` (everything is set up), `outcome<TAB>n<TAB>text`, `value<TAB>n<TAB>path<TAB>text`, `end`.
fn parse_record(text: &str) -> Recorded {
    let mut out = Recorded::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(4, '\t').collect();
        match fields[..] {
            ["outcome", n, what] => {
                let outcome = match what {
                    "applied" => Ok(Outcome::Applied),
                    "rejected" => Ok(Outcome::Rejected),
                    other => Err(other.to_string()),
                };
                out.outcomes.insert(n.parse().unwrap_or(0), outcome);
            }
            ["value", n, path, value] => {
                let step = out.values.entry(n.parse().unwrap_or(0)).or_default();
                step.insert(path.to_string(), value.to_string());
            }
            ["start"] => out.started = true,
            ["end"] => out.ended = true,
            _ => {}
        }
    }
    out
}

/// Replay counterexample `c` of `trace`. `Err` is a failure of the tools, not
/// of the implementation.
pub fn replay(
    req: &GenRequest,
    trace: &Trace,
    c: &Counterexample,
) -> Result<ReplayReport, ReplayError> {
    let mut report = ReplayReport {
        rule: c.rule.clone(),
        verdict: Verdict::Unsupported,
        reason: None,
        holds: None,
        violated_at: None,
        first_divergence: None,
        unobserved: Vec::new(),
        initial: Vec::new(),
        steps: Vec::new(),
    };
    let property = trace.properties.iter().find(|p| p.rule == c.rule);
    let (FindingKind::Property, Some(property)) = (c.kind, property) else {
        report.reason = Some(
            "only counterexamples to a safety rule can be judged on an implementation".to_string(),
        );
        return Ok(report);
    };
    let lang = lang(req.binding.meta.adapter);
    let name = lang.test_name(&format!(
        "replay_{}",
        crate::adapter::binding_stem(req.binding_file)
    ));
    let program = plan(req.prog, req.binding, &trace.objects, c)
        .and_then(|p| Ok((lang.render_replay(req.binding, &name, &p)?, p)));
    let (cases, plan) = match program {
        Ok(p) => p,
        Err(why) => {
            report.reason = Some(why.reason);
            return Ok(report);
        }
    };
    let readable: BTreeSet<&str> = plan.reads.iter().map(|r| r.path.as_str()).collect();
    report.unobserved = c
        .initial
        .iter()
        .filter(|a| !readable.contains(a.path.as_str()))
        .map(|a| a.path.clone())
        .collect();

    let code = lang.file(req, &cases).map_err(ReplayError::Gen)?;
    let path = lang.replay_path(req);
    let write = |p: &Path, text: &str| {
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| ReplayError::Write(dir.to_path_buf(), e))?;
        }
        std::fs::write(p, text).map_err(|e| ReplayError::Write(p.to_path_buf(), e))
    };
    write(&path, &code)?;
    let ran = crate::adapter::run_replay(lang, &name, &path, req.out_dir).map_err(ReplayError::Run);
    // Left where it ran, it would be a test that always passes.
    let kept = req.out_dir.join(format!(
        "{}.{}.txt",
        path.file_name().unwrap_or_default().to_string_lossy(),
        variable(&c.rule)
    ));
    write(&kept, &code)?;
    std::fs::remove_file(&path).map_err(|e| ReplayError::Write(path.clone(), e))?;
    let (record, failure) = ran?;
    judge_record(
        &mut report,
        req.prog,
        trace,
        c,
        property.scope,
        &parse_record(&record),
        failure,
    );
    Ok(report)
}

fn judge_record(
    report: &mut ReplayReport,
    prog: &Program,
    trace: &Trace,
    c: &Counterexample,
    scope: Scope,
    record: &Recorded,
    failure: Option<String>,
) {
    let mut expected: BTreeMap<&str, &str> = c
        .initial
        .iter()
        .map(|a| (a.path.as_str(), a.value.as_str()))
        .collect();
    let none = BTreeMap::new();
    let seen = |n: usize| record.values.get(&n).unwrap_or(&none);
    let observed_at = |n: usize| -> Vec<Assigned> {
        let assigned = seen(n).iter().map(|(path, value)| Assigned {
            path: path.clone(),
            value: value.clone(),
        });
        assigned.collect()
    };
    report.initial = observed_at(0);
    let mut diverge = |step, path: &str, expected: &str, observed: &str| {
        if report.first_divergence.is_none() && expected != observed {
            report.first_divergence = Some(Divergence {
                step,
                path: path.to_string(),
                expected: expected.to_string(),
                observed: observed.to_string(),
            });
        }
    };
    for (path, value) in seen(0) {
        if let Some(e) = expected.get(path.as_str()) {
            diverge(0, path, e, value);
        }
    }
    let mut stopped = None;
    for s in &c.steps {
        let called = s.kind != StepKind::Drop;
        let wanted = s.operation.as_ref().map(|_| {
            if s.rejected_by.is_empty() {
                Outcome::Applied
            } else {
                Outcome::Rejected
            }
        });
        let outcome = record.outcomes.get(&s.n);
        match outcome {
            Some(Err(why)) if stopped.is_none() => stopped = Some((s.n, why.clone())),
            None if called && stopped.is_none() => {
                let why = failure.clone();
                let why = why.unwrap_or_else(|| "it recorded no outcome".to_string());
                stopped = Some((s.n, why));
            }
            _ => {}
        }
        let observed = outcome.and_then(|o| o.as_ref().ok()).copied();
        if let (Some(w), Some(o)) = (wanted, observed) {
            diverge(s.n, "outcome", w.as_str(), o.as_str());
        }
        for v in &s.changes {
            if let Some(post) = &v.post {
                expected.insert(&v.path, post);
            }
        }
        let sent: BTreeMap<String, &str> = s
            .sent
            .iter()
            .flat_map(|m| {
                let fields = m.fields.iter();
                fields.map(move |f| (format!("{}.{}", m.label, f.path), f.value.as_str()))
            })
            .collect();
        for (path, value) in seen(s.n) {
            let e = expected.get(path.as_str()).or_else(|| sent.get(path));
            if let Some(e) = e {
                diverge(s.n, path, e, value);
            }
        }
        report.steps.push(ObservedStep {
            n: s.n,
            kind: s.kind,
            operation: s.operation.clone(),
            expected_outcome: wanted,
            observed_outcome: observed.filter(|_| wanted.is_some()),
            observed: observed_at(s.n),
        });
    }
    if let Some((step, why)) = stopped {
        report.verdict = Verdict::Error;
        report.reason = Some(if record.started {
            format!("the implementation stopped at step {step}: {why}")
        } else {
            format!("the replay could not be set up: {why}")
        });
        return;
    }
    if !record.ended {
        report.verdict = Verdict::Error;
        report.reason = Some(failure.unwrap_or_else(|| "the replay did not finish".to_string()));
        return;
    }

    // The rule on what was seen: after every step, or once all is quiet.
    let last = c.steps.len();
    let points: Vec<usize> = match scope {
        Scope::Always => (0..=last).collect(),
        Scope::Quiescent => vec![last],
    };
    for n in points {
        let before = if n == 0 { seen(0) } else { seen(n - 1) };
        match judge(prog, &trace.objects, &c.rule, &c.objects, before, seen(n)) {
            Ok(true) => report.holds = Some(true),
            Ok(false) => {
                report.holds = Some(false);
                report.violated_at = Some(n);
                report.verdict = Verdict::Reproduced;
                return;
            }
            Err(why) => {
                report.holds = None;
                report.reason = Some(why);
                return;
            }
        }
    }
    report.verdict = Verdict::NotReproduced;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_keep_tabs_and_errors_apart() {
        let r =
            parse_record("value\t0\ta.x\t\"a\tb\"\noutcome\t1\tapplied\noutcome\t2\tboom\nend\n");
        assert_eq!(r.values[&0]["a.x"], "\"a\tb\"");
        assert_eq!(r.outcomes[&1], Ok(Outcome::Applied));
        assert_eq!(r.outcomes[&2], Err("boom".to_string()));
        assert!(r.ended);
    }
}
