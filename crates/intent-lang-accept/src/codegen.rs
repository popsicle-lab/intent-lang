//! Deterministic test generation (D6): testspec + Z3 witnesses +
//! binding → test code. No LLM anywhere in this path — assertion logic
//! is a mechanical, auditable translation of requirement clauses.
//!
//! This module decides *what* is tested: which cases exist, their inputs,
//! which clause each assertion checks, what becomes a manual item. The
//! adapters (`crate::adapter`) only decide how a case is written in their
//! language, so every adapter tests the same clauses with the same data.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};

use intent_lang_core::analysis::{
    clause_index, intent_lifecycle, ClauseInfo, Executability, Lifecycle,
};
use intent_lang_core::program::declared_variant;
use intent_lang_core::vcgen::{intent_frame, invariant_goal};
use intent_lang_core::witness::{program_witnesses, Reach, ScenarioWitness, WitnessKind};
use intent_lang_syntax::ast::*;
use intent_lang_syntax::structure::intents_without_example;
use serde::{Deserialize, Serialize};

use crate::adapter::{lang, CaseCx};
use crate::binding::{Adapter, Binding, OpBinding};

// ── Manifest: test ↔ clause mapping, written next to the tests ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub kind: String,
    pub intent_file: String,
    pub binding_file: String,
    /// `meta.name`, else the binding file name; the source label of this
    /// binding's results in a merged report.
    pub binding_name: String,
    pub adapter: Adapter,
    /// Where the generated tests were written.
    pub test_file: String,
    pub tests: Vec<TestEntry>,
    pub manual_items: Vec<ManualItem>,
    /// All machine clause IDs covered by at least one test.
    pub machine_clause_ids: Vec<String>,
    /// Every machine-checked conditional clause (`A ==> B`) and the tests in
    /// which its condition holds. A clause without a condition is not listed.
    pub conditions: Vec<ConditionEntry>,
    /// goal name → clause IDs (via realized_by → intent clauses).
    pub goal_clauses: BTreeMap<String, Vec<String>>,
    /// Intents the requirements give no `example` for (`@asis` excluded).
    pub intents_without_example: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConditionEntry {
    pub clause_id: String,
    /// The ways the condition can hold, one per side of every `||`.
    pub branches: Vec<BranchEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BranchEntry {
    pub condition: String,
    pub reach: BranchReach,
    /// Why no state reaches the branch, or why that is not known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The other branches (by index) that the requirements allow to be false
    /// while this one holds.
    pub apart_from: Vec<usize>,
    /// Tests whose initial state makes the branch hold.
    pub tests: Vec<String>,
    /// Those of `tests` in which no other branch of the clause holds, unless
    /// the requirements make that impossible.
    pub tests_apart: Vec<String>,
    /// Tests whose initial state does not tell whether the branch holds; they
    /// record it when they run.
    pub undetermined_tests: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BranchReach {
    /// Some state satisfies the requirements with the branch holding.
    Reachable,
    /// The `require` clauses exclude every state in which it holds.
    Unreachable,
    /// Where it holds, the clauses ask for incompatible outcomes.
    Contradictory,
    /// The solver was not asked or gave no answer.
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TestEntry {
    /// The name the test runner reports for this test.
    pub name: String,
    pub scenario: String,
    pub clause_ids: Vec<String>,
    pub expect_reject: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualItem {
    pub clause_id: String,
    pub gap: Gap,
    pub reason: String,
}

/// Why a clause is not known to hold: what to do about it depends on this,
/// not on the wording of the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Gap {
    /// The implementation was seen to break the clause.
    Violated,
    /// A test that should have checked it broke: preparation, an unexpected
    /// error of the operation, a read that failed.
    Errored,
    /// An external test failed without saying that it was this clause.
    Unattributed,
    /// The operation has no `ops` entry in the binding.
    NoBinding,
    /// The binding leaves the operation to people (`[manual.X]`).
    ManualByDecision,
    /// The binding cannot read the state the clause speaks of, or does not
    /// say what a rejection looks like.
    NotObservable,
    /// The clause or a value it needs has no form in the test language.
    NotTranslatable,
    /// Quantified clauses are not checked by tests.
    Quantified,
    /// No initial state for a test could be solved.
    NoScenario,
    /// A generated test for it was not executed.
    NotRun,
    /// An earlier assertion failed in every test that would check it.
    Blocked,
    /// Only skipped external tests claim it.
    Skipped,
    /// Its condition held in no test.
    ConditionUnexercised,
    /// The `require` clauses exclude its condition.
    ConditionUnreachable,
    /// The clauses contradict each other where its condition holds.
    ConditionContradictory,
    /// Whether its condition held, or can hold, is not known.
    ConditionUnknown,
}

pub struct GenRequest<'a> {
    pub prog: &'a Program,
    pub binding: &'a Binding,
    pub intent_file: &'a Path,
    pub binding_file: &'a Path,
    /// Where `python-pytest` writes its test file. `go-test` and
    /// `rust-cargo` write into the package / crate named by `meta.target`.
    pub out_dir: &'a Path,
}

pub struct GenOutput {
    pub test_path: PathBuf,
    pub test_code: String,
    pub manifest: Manifest,
}

#[derive(Debug)]
pub enum GenError {
    /// A directory the generated tests refer to could not be resolved.
    Resolve {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The Go package directory holds no non-test `.go` file with a
    /// `package` clause, so the generated test cannot name its package.
    GoPackage { dir: PathBuf },
}

impl fmt::Display for GenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GenError::Resolve { path, source } => {
                write!(f, "cannot resolve {}: {source}", path.display())
            }
            GenError::GoPackage { dir } => write!(
                f,
                "cannot find the package name of {}: no non-test .go file with a `package` clause",
                dir.display()
            ),
        }
    }
}

impl std::error::Error for GenError {}

/// Why one case or clause cannot be generated; it becomes a manual item.
#[derive(Debug, Clone)]
pub(crate) struct Untranslatable {
    pub reason: String,
    pub gap: Gap,
}

impl Untranslatable {
    pub(crate) fn new(reason: impl Into<String>) -> Self {
        Untranslatable {
            reason: reason.into(),
            gap: Gap::NotTranslatable,
        }
    }

    fn unobservable(reason: impl Into<String>) -> Self {
        Untranslatable {
            reason: reason.into(),
            gap: Gap::NotObservable,
        }
    }
}

// ── Adapter-neutral plan ──────────────────────────────────────

/// The intent-level type of a value, which decides how adapters declare
/// and convert it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ValueTy {
    Int,
    Bool,
    Str,
    Enum(String),
    /// A struct, collection or other type with no literal form.
    Other(String),
}

/// A concrete value of an intent type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lit {
    Int(i64),
    Bool(bool),
    Str(String),
    /// `ty` is `None` when the variant name belongs to several enums.
    Enum {
        ty: Option<String>,
        variant: String,
    },
    /// A field of a type without a literal form (a nested struct, a
    /// collection) that no example or witness assigned.
    Absent(String),
}

/// A readable piece of state: `sender.balance`, read through
/// `state."Account.balance"`.
pub(crate) struct StatePath<'a> {
    /// Dotted path, also the key of Python snapshots.
    pub path: String,
    pub param: &'a str,
    pub read: &'a str,
    pub ty: ValueTy,
}

/// A clause expression with state reads resolved to snapshots.
#[derive(Debug, Clone)]
pub(crate) enum TExpr {
    Lit(Lit),
    Param(String),
    Pre(String),
    Post(String),
    Bin(Box<TExpr>, BinOp, Box<TExpr>),
    Not(Box<TExpr>),
    Neg(Box<TExpr>),
    Ite(Box<TExpr>, Box<TExpr>, Box<TExpr>),
}

/// The initial value of every parameter and state path a case sets.
type InitialState = BTreeMap<String, Lit>;

impl TExpr {
    /// The value in a case that starts from `state`; `None` when that does
    /// not decide it (post-state, a value the case does not set, overflow).
    fn eval(&self, state: &InitialState) -> Option<Lit> {
        match self {
            TExpr::Lit(l) => Some(l.clone()),
            TExpr::Param(p) => state.get(p).cloned(),
            TExpr::Pre(path) => state.get(path).cloned(),
            TExpr::Post(_) => None,
            TExpr::Not(x) => match x.eval(state)? {
                Lit::Bool(b) => Some(Lit::Bool(!b)),
                _ => None,
            },
            TExpr::Neg(x) => match x.eval(state)? {
                Lit::Int(v) => v.checked_neg().map(Lit::Int),
                _ => None,
            },
            TExpr::Ite(c, t, e) => match c.eval(state)? {
                Lit::Bool(true) => t.eval(state),
                Lit::Bool(false) => e.eval(state),
                _ => None,
            },
            TExpr::Bin(l, op, r) => eval_bin(l.eval(state), *op, r.eval(state)),
        }
    }

    fn holds(&self, state: &InitialState) -> Option<bool> {
        match self.eval(state)? {
            Lit::Bool(b) => Some(b),
            _ => None,
        }
    }
}

fn eval_bin(l: Option<Lit>, op: BinOp, r: Option<Lit>) -> Option<Lit> {
    // One side can decide a connective on its own.
    let decided = match op {
        BinOp::And => [&l, &r].contains(&&Some(Lit::Bool(false))).then_some(false),
        BinOp::Or => [&l, &r].contains(&&Some(Lit::Bool(true))).then_some(true),
        BinOp::Implies => {
            (l == Some(Lit::Bool(false)) || r == Some(Lit::Bool(true))).then_some(true)
        }
        _ => None,
    };
    if let Some(b) = decided {
        return Some(Lit::Bool(b));
    }
    let same = |a: &Lit, b: &Lit| match (a, b) {
        (Lit::Absent(_), _) | (_, Lit::Absent(_)) => None,
        // A variant literal whose enum is not known compares by name.
        (Lit::Enum { variant: a, .. }, Lit::Enum { variant: b, .. }) => Some(a == b),
        _ => Some(a == b),
    };
    match (l?, op, r?) {
        (a, BinOp::Eq, b) => same(&a, &b).map(Lit::Bool),
        (a, BinOp::Neq, b) => same(&a, &b).map(|eq| Lit::Bool(!eq)),
        (Lit::Bool(a), BinOp::And, Lit::Bool(b)) => Some(Lit::Bool(a && b)),
        (Lit::Bool(a), BinOp::Or, Lit::Bool(b)) => Some(Lit::Bool(a || b)),
        (Lit::Bool(a), BinOp::Implies, Lit::Bool(b)) => Some(Lit::Bool(!a || b)),
        (Lit::Int(a), op, Lit::Int(b)) => match op {
            BinOp::Add => a.checked_add(b).map(Lit::Int),
            BinOp::Sub => a.checked_sub(b).map(Lit::Int),
            BinOp::Mul => a.checked_mul(b).map(Lit::Int),
            BinOp::Div => a.checked_div_euclid(b).map(Lit::Int),
            BinOp::Mod => a.checked_rem_euclid(b).map(Lit::Int),
            BinOp::Lt => Some(Lit::Bool(a < b)),
            BinOp::Le => Some(Lit::Bool(a <= b)),
            BinOp::Gt => Some(Lit::Bool(a > b)),
            BinOp::Ge => Some(Lit::Bool(a >= b)),
            _ => None,
        },
        _ => None,
    }
}

/// The initial state a case sets up. A field its `construct` template never
/// mentions is left out: the object starts with whatever its constructor
/// chooses.
fn initial_state(inits: &[Init]) -> InitialState {
    let mut state = InitialState::new();
    for init in inits {
        match &init.value {
            InitValue::Scalar(l) => {
                state.insert(init.param.to_string(), l.clone());
            }
            InitValue::Struct { construct, fields } => {
                for (name, l) in fields {
                    if construct.contains(&format!("{{{name}}}")) {
                        state.insert(format!("{}.{name}", init.param), l.clone());
                    }
                }
            }
        }
    }
    state
}

/// One assertion. A failing assertion reports
/// `clause <clause_id> violated: <message>`, which is how results are
/// attributed back to clauses.
#[derive(Debug, Clone)]
pub(crate) struct Check {
    pub clause_id: String,
    pub expr: TExpr,
    pub message: String,
}

/// A branch of a condition whose truth only the run shows. The test records
/// it before its assertions.
#[derive(Debug, Clone)]
pub(crate) struct Observation {
    pub clause_id: String,
    pub branch: usize,
    pub expr: TExpr,
}

pub(crate) enum InitValue<'a> {
    Struct {
        construct: &'a str,
        fields: Vec<(&'a str, Lit)>,
    },
    Scalar(Lit),
}

pub(crate) struct Init<'a> {
    pub param: &'a str,
    pub value: InitValue<'a>,
}

pub(crate) enum Expect {
    /// The call succeeds and every check holds afterwards.
    Apply(Vec<Check>),
    /// The call is rejected as the binding describes and every readable
    /// path keeps its value.
    Reject { clause_id: String },
}

pub(crate) struct Case<'a> {
    pub comment: String,
    pub inits: Vec<Init<'a>>,
    pub expect: Expect,
    pub observations: Vec<Observation>,
    /// Drop the case when an earlier one starts from the same state.
    pub only_if_new: bool,
}

// ── Values ────────────────────────────────────────────────────

pub(crate) struct Model<'a> {
    enums: BTreeMap<&'a str, &'a [String]>,
    /// variant → the enums declaring it
    variant_owner: BTreeMap<&'a str, Vec<&'a str>>,
    structs: BTreeMap<&'a str, &'a [Field]>,
}

impl<'a> Model<'a> {
    pub(crate) fn new(prog: &'a Program) -> Self {
        let mut m = Model {
            enums: BTreeMap::new(),
            variant_owner: BTreeMap::new(),
            structs: BTreeMap::new(),
        };
        for d in &prog.declarations {
            match &d.node {
                Declaration::Enum(e) => {
                    m.enums.insert(&e.name, &e.variants);
                    for v in &e.variants {
                        m.variant_owner.entry(v).or_default().push(&e.name);
                    }
                }
                Declaration::Type(t) => {
                    m.structs.insert(&t.name, &t.fields);
                }
                _ => {}
            }
        }
        m
    }

    pub(crate) fn value_ty(&self, ty: &TypeExpr) -> ValueTy {
        match ty {
            TypeExpr::Named(n) => match n.as_str() {
                "Int" => ValueTy::Int,
                "Bool" => ValueTy::Bool,
                "String" => ValueTy::Str,
                other if self.enums.contains_key(other) => ValueTy::Enum(other.to_string()),
                other => ValueTy::Other(other.to_string()),
            },
            other => ValueTy::Other(other.to_string()),
        }
    }

    pub(crate) fn struct_of(&self, ty: &TypeExpr) -> Option<(&'a str, &'a [Field])> {
        match ty {
            TypeExpr::Named(n) => self
                .structs
                .get_key_value(n.as_str())
                .map(|(k, v)| (*k, *v)),
            _ => None,
        }
    }

    /// Variant names of an enum type as declared; none for other types.
    pub(crate) fn declared_variants(&self, ty: &ValueTy) -> Vec<String> {
        let ValueTy::Enum(e) = ty else {
            return Vec::new();
        };
        let all = self.enums.get(e.as_str()).copied().unwrap_or_default();
        let declared = all.iter().map(|v| declared_variant(e, v).to_string());
        declared.collect()
    }

    /// Bindings name variants as the requirements declare them.
    fn variant(&self, enum_name: &str, variant: &str) -> Lit {
        Lit::Enum {
            ty: Some(enum_name.to_string()),
            variant: declared_variant(enum_name, variant).to_string(),
        }
    }

    fn enum_lit(&self, variant: &str) -> Lit {
        match self.variant_owner.get(variant).map(Vec::as_slice) {
            Some([only]) => self.variant(only, variant),
            _ => Lit::Enum {
                ty: None,
                variant: variant.to_string(),
            },
        }
    }

    /// `Status` in `Status.Pending`.
    fn enum_named(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Ident(n) if self.enums.contains_key(n.as_str()) => Some(n.clone()),
            _ => None,
        }
    }

    pub(crate) fn default_lit(&self, ty: &ValueTy) -> Lit {
        match ty {
            ValueTy::Int => Lit::Int(0),
            ValueTy::Bool => Lit::Bool(false),
            ValueTy::Str => Lit::Str("x".to_string()),
            ValueTy::Enum(e) => match self.enums.get(e.as_str()).and_then(|vs| vs.first()) {
                Some(v) => self.variant(e, v),
                None => Lit::Absent(e.clone()),
            },
            ValueTy::Other(t) => Lit::Absent(t.clone()),
        }
    }

    /// A Z3 model value (`-3`, `true`, `"ab"`, `Pending`) of type `ty`.
    pub(crate) fn model_lit(&self, raw: &str, ty: &ValueTy) -> Result<Lit, Untranslatable> {
        let t = raw.trim();
        let bad = || {
            Untranslatable::new(format!(
                "witness value `{t}` is not a literal of the field's type"
            ))
        };
        match ty {
            ValueTy::Int => t.parse().map(Lit::Int).map_err(|_| bad()),
            ValueTy::Bool => match t {
                "true" => Ok(Lit::Bool(true)),
                "false" => Ok(Lit::Bool(false)),
                _ => Err(bad()),
            },
            ValueTy::Str => t
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .map(|s| Lit::Str(s.replace("\"\"", "\"")))
                .ok_or_else(bad),
            ValueTy::Enum(e) => {
                let variant = t.rsplit('.').next().unwrap_or(t);
                Ok(self.variant(e, variant))
            }
            ValueTy::Other(_) => Err(bad()),
        }
    }

    /// An `example` value: a literal expression of type `ty`.
    fn example_lit(&self, e: &Spanned<Expr>, ty: &ValueTy) -> Result<Lit, Untranslatable> {
        let lit = match (&e.node, ty) {
            (Expr::Paren(inner), _) => return self.example_lit(inner, ty),
            (Expr::IntLit(v), ValueTy::Int) => Some(Lit::Int(*v)),
            (Expr::UnaryOp(UnaryOp::Neg, inner), ValueTy::Int) => match &inner.node {
                Expr::IntLit(v) => Some(Lit::Int(-v)),
                _ => None,
            },
            (Expr::BoolLit(b), ValueTy::Bool) => Some(Lit::Bool(*b)),
            (Expr::StringLit(s), ValueTy::Str) => Some(Lit::Str(s.clone())),
            (Expr::Ident(v), ValueTy::Enum(en)) | (Expr::FieldAccess(_, v), ValueTy::Enum(en)) => {
                Some(self.variant(en, v))
            }
            _ => None,
        };
        lit.ok_or_else(|| {
            Untranslatable::new(format!(
                "example value `{}` is not a literal of the field's type",
                intent_lang_core::analysis::expr_to_text(e)
            ))
        })
    }
}

// ── Expression translation ────────────────────────────────────

fn flatten_path(e: &Expr) -> Option<String> {
    match e {
        Expr::Ident(n) => Some(n.clone()),
        Expr::FieldAccess(base, field) => Some(format!("{}.{field}", flatten_path(&base.node)?)),
        Expr::Paren(inner) => flatten_path(&inner.node),
        _ => None,
    }
}

/// The value a case assigns to a dotted path or parameter name, if any.
type ValueOf<'f> = dyn Fn(&str, &ValueTy) -> Option<Result<Lit, Untranslatable>> + 'f;

struct IntentPlan<'a> {
    intent: &'a IntentDecl,
    op: &'a OpBinding,
    params: BTreeSet<&'a str>,
    paths: Vec<StatePath<'a>>,
}

impl<'a> IntentPlan<'a> {
    fn readable(&self, path: &str) -> bool {
        self.paths.iter().any(|p| p.path == path)
    }

    fn texpr(&self, model: &Model, e: &Spanned<Expr>) -> Result<TExpr, Untranslatable> {
        let rec = |x: &Spanned<Expr>| self.texpr(model, x).map(Box::new);
        match &e.node {
            Expr::IntLit(v) => Ok(TExpr::Lit(Lit::Int(*v))),
            Expr::BoolLit(b) => Ok(TExpr::Lit(Lit::Bool(*b))),
            Expr::StringLit(s) => Ok(TExpr::Lit(Lit::Str(s.clone()))),
            Expr::Ident(n) if self.params.contains(n.as_str()) => Ok(TExpr::Param(n.clone())),
            Expr::Ident(n) if model.variant_owner.contains_key(n.as_str()) => {
                Ok(TExpr::Lit(model.enum_lit(n)))
            }
            Expr::Ident(n) => Err(Untranslatable::new(format!("unknown identifier `{n}`"))),
            Expr::FieldAccess(base, variant) if model.enum_named(&base.node).is_some() => {
                Ok(TExpr::Lit(Lit::Enum {
                    ty: model.enum_named(&base.node),
                    variant: variant.clone(),
                }))
            }
            // `invariant_goal` primes every field access, `Status.Pending` too.
            Expr::Prime(inner) if matches!(&inner.node, Expr::FieldAccess(b, _) if model.enum_named(&b.node).is_some()) => {
                self.texpr(model, inner)
            }
            Expr::Prime(inner) => {
                let path = flatten_path(&inner.node)
                    .ok_or_else(|| Untranslatable::new("primed non-path expression"))?;
                if self.readable(&path) {
                    Ok(TExpr::Post(path))
                } else {
                    Err(Untranslatable::unobservable(format!(
                        "state `{path}` not observable in binding"
                    )))
                }
            }
            Expr::FieldAccess(..) => {
                let path = flatten_path(&e.node)
                    .ok_or_else(|| Untranslatable::new("complex field access"))?;
                if self.readable(&path) {
                    Ok(TExpr::Pre(path))
                } else {
                    Err(Untranslatable::unobservable(format!(
                        "state `{path}` not observable in binding"
                    )))
                }
            }
            Expr::BinOp(l, op, r) => Ok(TExpr::Bin(rec(l)?, *op, rec(r)?)),
            Expr::UnaryOp(UnaryOp::Not, o) => Ok(TExpr::Not(rec(o)?)),
            Expr::UnaryOp(UnaryOp::Neg, o) => Ok(TExpr::Neg(rec(o)?)),
            Expr::IfThenElse(c, t, el) => Ok(TExpr::Ite(rec(c)?, rec(t)?, rec(el)?)),
            Expr::Paren(inner) => self.texpr(model, inner),
            Expr::Forall(..) | Expr::Exists(..) => {
                Err(Untranslatable::new("quantifier (D7: manual)"))
            }
            Expr::Call(name, _) => Err(Untranslatable::new(format!(
                "function call `{name}` not translatable"
            ))),
            Expr::Index(..) => Err(Untranslatable::new("Seq/Set indexing not supported")),
        }
    }

    /// Initial values of every parameter from `values` (dotted path or
    /// parameter name → value), defaults for the rest.
    fn inits(
        &self,
        model: &Model<'a>,
        binding: &'a Binding,
        value_of: &ValueOf,
    ) -> Result<Vec<Init<'a>>, Untranslatable> {
        let mut out = Vec::new();
        for p in &self.intent.params {
            let value = match model.struct_of(&p.ty) {
                Some((tn, fields)) => {
                    let tb = binding
                        .types
                        .get(tn)
                        .ok_or_else(|| Untranslatable::new(format!("no types.{tn} binding")))?;
                    let mut lits = Vec::new();
                    for f in fields {
                        let ty = model.value_ty(&f.ty);
                        let lit = match value_of(&format!("{}.{}", p.name, f.name), &ty) {
                            Some(v) => v?,
                            None => model.default_lit(&ty),
                        };
                        lits.push((f.name.as_str(), lit));
                    }
                    InitValue::Struct {
                        construct: &tb.construct,
                        fields: lits,
                    }
                }
                None => {
                    let ty = model.value_ty(&p.ty);
                    InitValue::Scalar(match value_of(&p.name, &ty) {
                        Some(v) => v?,
                        None => model.default_lit(&ty),
                    })
                }
            };
            out.push(Init {
                param: &p.name,
                value,
            });
        }
        Ok(out)
    }
}

// ── Generator ─────────────────────────────────────────────────

/// Every character but ASCII letters and digits becomes `_`: test names,
/// file and directory names derived from intent, scenario and binding names.
pub fn slug(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Collects tests and manual items while the cases of one file are built.
struct Sink {
    code: String,
    tests: Vec<TestEntry>,
    manual: Vec<ManualItem>,
    conditions: Vec<ConditionEntry>,
}

impl Sink {
    fn manual(&mut self, clause_ids: &[String], gap: Gap, reason: &str) {
        self.manual.extend(clause_ids.iter().map(|id| ManualItem {
            clause_id: id.clone(),
            gap,
            reason: reason.to_string(),
        }));
    }

    fn untranslatable(&mut self, clause_ids: &[String], why: &Untranslatable) {
        self.manual(clause_ids, why.gap, &why.reason);
    }
}

pub fn generate(req: &GenRequest) -> Result<GenOutput, GenError> {
    let GenRequest { prog, binding, .. } = *req;
    let lang = lang(binding.meta.adapter);
    let index = clause_index(prog);
    let witnesses = program_witnesses(prog);
    let model = Model::new(prog);

    let mut sink = Sink {
        code: String::new(),
        tests: Vec::new(),
        manual: Vec::new(),
        conditions: Vec::new(),
    };

    for d in &prog.declarations {
        let Declaration::Intent(intent) = &d.node else {
            continue;
        };
        // asis intents are legacy track — skip acceptance.
        if intent_lifecycle(intent) == Lifecycle::AsIs {
            continue;
        }
        let infos: Vec<&ClauseInfo> = index.iter().filter(|c| c.owner == intent.name).collect();
        let Some(op) = binding.ops.get(&intent.name) else {
            let ids: Vec<String> = infos.iter().map(|c| c.id.clone()).collect();
            match binding.manual.get(&intent.name) {
                Some(m) => sink.manual(&ids, Gap::ManualByDecision, &m.reason),
                None => sink.manual(
                    &ids,
                    Gap::NoBinding,
                    &format!("no ops.{} binding — operation not mapped", intent.name),
                ),
            }
            continue;
        };

        let mut paths = Vec::new();
        for p in &intent.params {
            let Some((tn, fields)) = model.struct_of(&p.ty) else {
                continue;
            };
            for f in fields {
                if let Some(sb) = binding.state.get(&format!("{tn}.{}", f.name)) {
                    paths.push(StatePath {
                        path: format!("{}.{}", p.name, f.name),
                        param: &p.name,
                        read: &sb.read,
                        ty: model.value_ty(&f.ty),
                    });
                }
            }
        }
        let plan = IntentPlan {
            intent,
            op,
            params: intent.params.iter().map(|p| p.name.as_str()).collect(),
            paths,
        };
        let witness = witnesses.iter().find(|w| w.intent == intent.name);
        gen_intent(req, &model, &plan, &infos, witness, &mut sink);
    }

    let mut machine_ids: Vec<String> = sink
        .tests
        .iter()
        .flat_map(|t| t.clause_ids.iter().cloned())
        .collect();
    machine_ids.sort();
    machine_ids.dedup();
    let mut manual = sink.manual;
    manual.sort_by(|a, b| a.clause_id.cmp(&b.clause_id).then(a.reason.cmp(&b.reason)));
    manual.dedup_by(|a, b| a.clause_id == b.clause_id && a.reason == b.reason);

    // goal → clause IDs rollup input (D9).
    let mut goal_clauses: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for d in &prog.declarations {
        if let Declaration::Goal(g) = &d.node {
            let ids = g
                .realized_by
                .iter()
                .flat_map(|owner| index.iter().filter(move |c| &c.owner == owner))
                .map(|c| c.id.clone())
                .collect();
            goal_clauses.insert(g.name.clone(), ids);
        }
    }

    let asis: BTreeSet<&str> = prog
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Intent(i) if intent_lifecycle(i) == Lifecycle::AsIs => {
                Some(i.name.as_str())
            }
            _ => None,
        })
        .collect();
    let test_path = lang.test_path(req);
    let test_code = lang.file(req, &sink.code)?;
    Ok(GenOutput {
        manifest: Manifest {
            kind: "intent.acceptance_manifest".to_string(),
            intent_file: req.intent_file.to_string_lossy().replace('\\', "/"),
            binding_file: req.binding_file.to_string_lossy().replace('\\', "/"),
            binding_name: binding.name(req.binding_file),
            adapter: binding.meta.adapter,
            test_file: test_path.to_string_lossy().replace('\\', "/"),
            tests: sink.tests,
            manual_items: manual,
            machine_clause_ids: machine_ids,
            conditions: sink.conditions,
            goal_clauses,
            intents_without_example: intents_without_example(prog)
                .into_iter()
                .map(|(name, _)| name)
                .filter(|n| !asis.contains(n.as_str()))
                .collect(),
        },
        test_path,
        test_code,
    })
}

fn gen_intent(
    req: &GenRequest,
    model: &Model,
    plan: &IntentPlan,
    infos: &[&ClauseInfo],
    witness: Option<&intent_lang_core::witness::IntentWitnesses>,
    sink: &mut Sink,
) {
    let binding = req.binding;
    let intent = plan.intent;
    let lang = lang(binding.meta.adapter);
    let cx = CaseCx {
        binding,
        op: plan.op,
        params: &intent.params,
        paths: &plan.paths,
    };

    // Ensures and invariants (post) as checks; untranslatable ones and
    // quantified clauses (D7) become manual items once, here.
    let mut checks = Vec::new();
    for (cl, info) in intent.clauses.iter().zip(infos) {
        if cl.node.kind == ClauseKind::Require {
            continue;
        }
        if info.executability == Executability::Manual {
            sink.manual(
                std::slice::from_ref(&info.id),
                Gap::Quantified,
                "quantified clause — manual until `state` semantics land (D7)",
            );
            continue;
        }
        // An invariant is checked as it is proved: of the post-state. Read as
        // written, `invariant x >= 0` would only test the input.
        let checked = match cl.node.kind {
            ClauseKind::Invariant => invariant_goal(&cl.node.expr),
            _ => cl.node.expr.clone(),
        };
        match plan.texpr(model, &checked) {
            Ok(expr) => checks.push(Check {
                clause_id: info.id.clone(),
                expr,
                message: info.text.clone(),
            }),
            Err(why) => sink.untranslatable(std::slice::from_ref(&info.id), &why),
        }
    }
    // D2 frame: readable paths outside the frame must be unchanged.
    if let Some(frame) = intent_frame(intent) {
        let frame_id = format!("{}/frame", intent.name);
        for p in plan.paths.iter().filter(|p| !frame.contains(&p.path)) {
            checks.push(Check {
                clause_id: frame_id.clone(),
                expr: TExpr::Bin(
                    Box::new(TExpr::Post(p.path.clone())),
                    BinOp::Eq,
                    Box::new(TExpr::Pre(p.path.clone())),
                ),
                message: format!("`{}` outside `modifies` frame must be unchanged", p.path),
            });
        }
    }

    let mut conditions = planned_conditions(model, plan, witness, &checks);
    let mut applied: Vec<InitialState> = Vec::new();
    let mut emit = |sink: &mut Sink,
                    base: String,
                    scenario: String,
                    mut case: Case,
                    ids_on_failure: &[String]| {
        let state = initial_state(&case.inits);
        let applies = matches!(case.expect, Expect::Apply(_));
        // An example or another witness already runs this very case.
        if case.only_if_new && applied.contains(&state) {
            return;
        }
        let name = lang.test_name(&base);
        if applies {
            case.observations = conditions.iter().flat_map(|c| c.open(&state)).collect();
        }
        match lang.render_case(&cx, &name, &case) {
            Ok(code) => {
                sink.code.push_str(&code);
                if applies {
                    for c in &mut conditions {
                        c.record(&name, &state);
                    }
                    applied.push(state);
                }
                let (clause_ids, expect_reject) = match &case.expect {
                    Expect::Apply(cs) => {
                        let mut ids: Vec<String> = Vec::new();
                        for c in cs {
                            if !ids.contains(&c.clause_id) {
                                ids.push(c.clause_id.clone());
                            }
                        }
                        (ids, false)
                    }
                    Expect::Reject { clause_id, .. } => (vec![clause_id.clone()], true),
                };
                sink.tests.push(TestEntry {
                    name,
                    scenario,
                    clause_ids,
                    expect_reject,
                });
            }
            Err(why) => sink.untranslatable(ids_on_failure, &why),
        }
    };

    // D5/D8 data source order: example blocks first (human-picked
    // business values), then Z3 witnesses for boundary/negative.
    let examples = req.prog.declarations.iter().filter_map(|d| match &d.node {
        Declaration::Example(ex) if ex.intent == intent.name => Some(ex),
        _ => None,
    });
    for (no, ex) in examples.enumerate() {
        let example_id = format!("{}/example[{no}]", intent.name);
        let ids = std::slice::from_ref(&example_id);
        match example_case(model, plan, binding, ex, &example_id, &checks) {
            Ok(case) => {
                let base = format!(
                    "{}__example_{no}_{}",
                    slug(&intent.name),
                    slug(ex.title.as_deref().unwrap_or("untitled"))
                );
                emit(sink, base, format!("example[{no}]"), case, ids);
            }
            Err(why) => sink.untranslatable(ids, &why),
        }
    }

    if let Some(w) = witness {
        for sc in &w.scenarios {
            // A clause that is not checked needs no scenario of its own.
            if sc.kind == WitnessKind::Condition
                && !checks.iter().any(|c| sc.clause_ids.contains(&c.clause_id))
            {
                continue;
            }
            let case = match witness_case(model, plan, binding, sc, &checks) {
                Ok(Some(case)) => case,
                Ok(None) => continue,
                Err(why) => {
                    sink.untranslatable(&sc.clause_ids, &why);
                    continue;
                }
            };
            let base = format!("{}__{}", slug(&intent.name), slug(&sc.label));
            emit(sink, base, sc.label.clone(), case, &sc.clause_ids);
        }
        for u in &w.unsolved {
            // Witness solving failures worth surfacing as manual items.
            if !u.starts_with("violates") || u.contains("unknown") {
                sink.manual(&[format!("{}/witness", intent.name)], Gap::NoScenario, u);
            }
        }
    }

    // A translatable clause that no generated test carries would vanish
    // from the report; it is a manual item instead.
    let covered: BTreeSet<&str> = sink
        .tests
        .iter()
        .flat_map(|t| t.clause_ids.iter().map(String::as_str))
        .collect();
    let lost: Vec<String> = checks
        .iter()
        .map(|c| c.clause_id.clone())
        .filter(|id| !covered.contains(id.as_str()))
        .collect();
    sink.manual(
        &lost,
        Gap::NoScenario,
        "no generated test case could exercise this clause",
    );
    sink.conditions
        .extend(conditions.into_iter().map(|c| c.entry));
}

/// The condition of a checked clause, with its branches ready to evaluate.
struct PlannedCondition {
    entry: ConditionEntry,
    /// Per branch: its expression and the branches it can hold apart from.
    branches: Vec<(TExpr, Vec<usize>)>,
}

impl PlannedCondition {
    /// The branches `state` does not decide.
    fn open(&self, state: &InitialState) -> Vec<Observation> {
        self.branches
            .iter()
            .enumerate()
            .filter(|(_, (e, _))| e.holds(state).is_none())
            .map(|(branch, (e, _))| Observation {
                clause_id: self.entry.clause_id.clone(),
                branch,
                expr: e.clone(),
            })
            .collect()
    }

    fn record(&mut self, test: &str, state: &InitialState) {
        let holds: Vec<Option<bool>> = self.branches.iter().map(|(e, _)| e.holds(state)).collect();
        for (k, branch) in self.entry.branches.iter_mut().enumerate() {
            match holds[k] {
                Some(true) => {
                    branch.tests.push(test.to_string());
                    if self.branches[k].1.iter().all(|o| holds[*o] == Some(false)) {
                        branch.tests_apart.push(test.to_string());
                    }
                }
                Some(false) => {}
                None => branch.undetermined_tests.push(test.to_string()),
            }
        }
    }
}

fn planned_conditions(
    model: &Model,
    plan: &IntentPlan,
    witness: Option<&intent_lang_core::witness::IntentWitnesses>,
    checks: &[Check],
) -> Vec<PlannedCondition> {
    let mut out = Vec::new();
    for c in witness.map_or(&[][..], |w| &w.conditions) {
        if !checks.iter().any(|k| k.clause_id == c.clause_id) {
            continue;
        }
        let branches: Result<Vec<_>, Untranslatable> = c
            .branches
            .iter()
            .map(|b| Ok((plan.texpr(model, &b.expr)?, b.apart_from.clone())))
            .collect();
        // The whole clause translated, so its condition does too.
        let Ok(branches) = branches else { continue };
        let entries = c.branches.iter().map(|b| {
            let (reach, reason) = match &b.reach {
                Reach::Reachable => (BranchReach::Reachable, None),
                Reach::Unreachable => (
                    BranchReach::Unreachable,
                    Some("the condition can never hold when every require holds".to_string()),
                ),
                Reach::Contradictory => (
                    BranchReach::Contradictory,
                    Some(
                        "the clauses ask for incompatible outcomes whenever the condition holds"
                            .to_string(),
                    ),
                ),
                Reach::Unknown(m) => (BranchReach::Unknown, Some(m.clone())),
            };
            BranchEntry {
                condition: b.text.clone(),
                reach,
                reason,
                apart_from: b.apart_from.clone(),
                tests: Vec::new(),
                tests_apart: Vec::new(),
                undetermined_tests: Vec::new(),
            }
        });
        out.push(PlannedCondition {
            entry: ConditionEntry {
                clause_id: c.clause_id.clone(),
                branches: entries.collect(),
            },
            branches,
        });
    }
    out
}

fn example_case<'a>(
    model: &Model<'a>,
    plan: &IntentPlan<'a>,
    binding: &'a Binding,
    ex: &ExampleDecl,
    example_id: &str,
    checks: &[Check],
) -> Result<Case<'a>, Untranslatable> {
    let given: BTreeMap<String, &Spanned<Expr>> = ex
        .given
        .iter()
        .filter_map(|b| Some((flatten_path(&b.path.node)?, &b.value)))
        .collect();
    let inits = plan.inits(model, binding, &|path, ty| {
        given.get(path).map(|v| model.example_lit(v, ty))
    })?;

    // expect → post-state equality checks against author's literals (D5).
    let mut all = Vec::new();
    for b in &ex.expect {
        let Expr::Prime(inner) = &b.path.node else {
            continue;
        };
        let Some(path) = flatten_path(&inner.node) else {
            continue;
        };
        let Some(sp) = plan.paths.iter().find(|p| p.path == path) else {
            return Err(Untranslatable::unobservable(format!(
                "state `{path}` not observable in binding"
            )));
        };
        let lit = model.example_lit(&b.value, &sp.ty)?;
        all.push(Check {
            clause_id: example_id.to_string(),
            message: format!(
                "expected {path}' == {}",
                intent_lang_core::analysis::expr_to_text(&b.value)
            ),
            expr: TExpr::Bin(
                Box::new(TExpr::Post(path)),
                BinOp::Eq,
                Box::new(TExpr::Lit(lit)),
            ),
        });
    }
    all.extend_from_slice(checks);
    Ok(Case {
        comment: format!(
            "example: {} (D5 — author-picked business values)",
            ex.title.as_deref().unwrap_or("untitled")
        ),
        inits,
        expect: Expect::Apply(all),
        observations: Vec::new(),
        only_if_new: false,
    })
}

/// `Ok(None)`: the scenario has nothing to test (no checks, or a violated
/// caller contract without `else reject`, whose behavior is unspecified).
fn witness_case<'a>(
    model: &Model<'a>,
    plan: &IntentPlan<'a>,
    binding: &'a Binding,
    sc: &ScenarioWitness,
    checks: &[Check],
) -> Result<Option<Case<'a>>, Untranslatable> {
    let expect = match sc.kind {
        WitnessKind::Happy | WitnessKind::Boundary | WitnessKind::Condition => {
            if checks.is_empty() {
                return Ok(None);
            }
            Expect::Apply(checks.to_vec())
        }
        WitnessKind::ViolatesRequire if !sc.expect_reject => return Ok(None),
        WitnessKind::ViolatesRequire => {
            let Some(clause_id) = sc.clause_ids.first() else {
                return Err(Untranslatable::new(format!(
                    "witness `{}` names no clause",
                    sc.label
                )));
            };
            if plan.op.reject.is_none() {
                return Err(Untranslatable::unobservable(format!(
                    "clause has `else reject` but ops.{} declares no reject_signal",
                    plan.intent.name
                )));
            }
            Expect::Reject {
                clause_id: clause_id.clone(),
            }
        }
    };
    let inits = plan.inits(model, binding, &|path, ty| {
        sc.values.get(path).map(|raw| model.model_lit(raw, ty))
    })?;
    let comment = match &expect {
        Expect::Apply(_) => format!("scenario: {} (Z3 witness)", sc.label),
        Expect::Reject { .. } => format!(
            "scenario: {} — expect reject + state unchanged (D3)",
            sc.label
        ),
    };
    Ok(Some(Case {
        comment,
        inits,
        expect,
        observations: Vec::new(),
        only_if_new: sc.kind == WitnessKind::Condition,
    }))
}
