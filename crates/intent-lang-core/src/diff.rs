//! `intent diff` / `intent impact`: what a change to the requirements means.
//!
//! Two versions of a program (a file with its imports, or a directory) are
//! compared declaration by declaration. For an operation (`intent`, `safety`
//! or `theorem`) the solver decides the direction of the change, separately
//! for what it accepts and for what it promises:
//!
//! - precondition: is there a state the old version accepts and the new one
//!   refuses (tighter), or the other way round (looser)?
//! - postcondition: among states both accept, is there an outcome the old
//!   version allows and the new one forbids (stronger), or the other way
//!   round (weaker)?
//!
//! The state the solver finds is the example shown with the answer. A
//! question that cannot be answered is `undetermined` with a reason, never a
//! guess. The one assumption made, that an enum value was renamed, is listed
//! in the report.
//!
//! Integers are unbounded, as in `intent check`. An enum has the variants of
//! both versions. The frame (`modifies`) is reported on its own and does not
//! take part in the postcondition: every new `ensure` on a path the
//! operation did not touch before would otherwise count as a broken promise.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use intent_lang_syntax::ast::*;
use serde::Serialize;

use crate::analysis::expr_to_text;
use crate::annotations::{goal_id, goal_mark};
use crate::condition::{and, negate, rewrite};
use crate::program::{normalize, ResolvedFile};
use crate::smt::{solve_constraints_within, SatOutcome, SolverLimits, StateValue};
use crate::vcgen::{
    collect_primed_paths, collect_unprimed_paths, intent_frame, invariant_goal, SmtDecl, VcKind,
    VerificationCondition,
};

// ── Report ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct DiffReport {
    /// Goals that changed or whose operations did.
    pub goals: Vec<GoalChanges>,
    /// Changed operations no goal of either version claims.
    pub unclaimed_operations: Vec<String>,
    pub changes: Vec<Change>,
    /// Declarations that are now in another file and otherwise the same.
    pub moved: Vec<Moved>,
    /// Enum values taken to be the same under a new name.
    pub assumed_renames: Vec<RenamedValue>,
    pub summary: DiffSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenamedValue {
    #[serde(rename = "enum")]
    pub enum_name: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoalChanges {
    /// From `@id("…")`.
    pub id: Option<String>,
    pub name: String,
    /// `capability` or `guardrail`, from the goal's annotation.
    pub kind: Option<String>,
    /// The annotation's argument: the capability the goal belongs to.
    pub group: Option<String>,
    pub change: GoalChange,
    /// Changed operations that realize the goal, by name.
    pub operations: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GoalChange {
    Unchanged,
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Serialize)]
pub struct Moved {
    pub decl_kind: DeclKind,
    pub name: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeclKind {
    Intent,
    Safety,
    Theorem,
    Goal,
    Product,
    Type,
    Enum,
    Function,
    Axiom,
    Coverage,
}

impl DeclKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DeclKind::Intent => "intent",
            DeclKind::Safety => "safety",
            DeclKind::Theorem => "theorem",
            DeclKind::Goal => "goal",
            DeclKind::Product => "product",
            DeclKind::Type => "type",
            DeclKind::Enum => "enum",
            DeclKind::Function => "function",
            DeclKind::Axiom => "axiom",
            DeclKind::Coverage => "coverage",
        }
    }

    fn is_operation(self) -> bool {
        matches!(
            self,
            DeclKind::Intent | DeclKind::Safety | DeclKind::Theorem
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeKind {
    Added,
    Removed,
    Modified,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub kind: ChangeKind,
    pub decl_kind: DeclKind,
    pub name: String,
    /// The file declaring it: in the new version, or the old one if removed.
    pub file: String,
    /// Removed, looser, promising less, or undetermined.
    pub potentially_breaking: bool,
    /// `+` / `-` lines, each naming what it is about.
    pub details: Vec<String>,
    /// For `intent`, `safety` and `theorem`: the goals it realizes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goals: Option<Vec<String>>,
    /// For a modified `intent`, `safety` or `theorem`.
    #[serde(flatten)]
    pub comparison: Option<OperationComparison>,
}

impl Change {
    /// Whether anything but the wording changed, as far as can be told.
    pub fn changes_meaning(&self) -> bool {
        match &self.comparison {
            None => true,
            Some(c) => {
                !c.precondition.direction.keeps_meaning()
                    || !c.postcondition.direction.keeps_meaning()
                    || !c.reject.is_empty()
                    || !c.frame.is_empty()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OperationComparison {
    pub precondition: Comparison,
    pub postcondition: Comparison,
    /// Clauses that were added or removed.
    pub clauses: Vec<ClauseChange>,
    pub reject: RejectChange,
    pub frame: FrameChange,
}

#[derive(Debug, Clone, Serialize)]
pub struct Comparison {
    pub direction: Direction,
    /// A state (or outcome) the old version allows and the new one does not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub excluded: Option<Vec<StateValue>>,
    /// A state (or outcome) only the new version allows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub admitted: Option<Vec<StateValue>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Direction {
    /// The clauses are the same text.
    Unchanged,
    /// Other wording, same meaning.
    Equivalent,
    /// Precondition: some states are no longer accepted.
    Tighter,
    /// Precondition: more states are accepted.
    Looser,
    /// Postcondition: some outcomes are no longer allowed.
    Stronger,
    /// Postcondition: more outcomes are allowed.
    Weaker,
    /// Both ways, in different states.
    Mixed,
    Undetermined,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::Unchanged => "unchanged",
            Direction::Equivalent => "equivalent",
            Direction::Tighter => "tighter",
            Direction::Looser => "looser",
            Direction::Stronger => "stronger",
            Direction::Weaker => "weaker",
            Direction::Mixed => "mixed",
            Direction::Undetermined => "undetermined",
        }
    }

    fn keeps_meaning(self) -> bool {
        matches!(self, Direction::Unchanged | Direction::Equivalent)
    }

    fn may_break(self) -> bool {
        matches!(
            self,
            Direction::Looser | Direction::Weaker | Direction::Mixed | Direction::Undetermined
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reason {
    pub code: ReasonCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReasonCode {
    /// The old clauses read state the new version does not have.
    FieldsChanged,
    /// A state path both versions use has another type.
    TypeChanged,
    /// The old clauses use an enum value the new version dropped while the
    /// new ones use one it introduced: possibly the same value renamed.
    EnumValuesChanged,
    /// No state satisfies both preconditions, so there is no outcome to
    /// compare.
    NoCommonState,
    /// The solver gave no answer within its limits.
    SolverLimit,
    /// A form the solver encoding does not cover.
    Unsupported,
    /// Not a failure: the old postcondition allowed no outcome at all, so
    /// anything satisfiable counts as weaker.
    OldContradictory,
}

#[derive(Debug, Clone, Serialize)]
pub struct ClauseChange {
    /// `added` or `removed`.
    pub change: ChangeKind,
    pub id: String,
    /// `require`, `ensure`, `invariant`, or `body` for a theorem.
    pub clause_kind: &'static str,
    pub text: String,
    pub else_reject: bool,
    pub effect: ClauseEffect,
    /// The state or outcome this clause alone decides.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<Vec<StateValue>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClauseEffect {
    /// The clauses of the other version already imply it.
    Implied,
    ChangesBehavior,
    Undetermined,
}

/// Rules whose violation must (no longer) be rejected, the rule itself being
/// the same. By clause ID in the new version.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RejectChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

impl RejectChange {
    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

/// State paths the operation may (no longer) modify; `*` for all of them.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FrameChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    /// Those of `added` no `ensure` says anything about.
    pub unconstrained: Vec<String>,
}

impl FrameChange {
    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DiffSummary {
    pub added: usize,
    pub removed: usize,
    pub modified: usize,
    pub moved: usize,
    pub potentially_breaking: usize,
    /// Modified `intent`, `safety` and `theorem` declarations.
    pub operations: OperationSummary,
    pub solver_queries: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OperationSummary {
    pub compared: usize,
    /// Only the wording changed.
    pub equivalent: usize,
    /// The precondition or the postcondition is undetermined.
    pub undetermined: usize,
    /// How often each reason code left one undetermined.
    pub undetermined_reasons: BTreeMap<ReasonCode, usize>,
    pub precondition: DirectionCounts,
    pub postcondition: DirectionCounts,
    pub reject_added: usize,
    pub reject_removed: usize,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct DirectionCounts {
    pub unchanged: usize,
    pub equivalent: usize,
    pub tighter: usize,
    pub looser: usize,
    pub stronger: usize,
    pub weaker: usize,
    pub mixed: usize,
    pub undetermined: usize,
}

impl DirectionCounts {
    fn count(&mut self, d: Direction) {
        *match d {
            Direction::Unchanged => &mut self.unchanged,
            Direction::Equivalent => &mut self.equivalent,
            Direction::Tighter => &mut self.tighter,
            Direction::Looser => &mut self.looser,
            Direction::Stronger => &mut self.stronger,
            Direction::Weaker => &mut self.weaker,
            Direction::Mixed => &mut self.mixed,
            Direction::Undetermined => &mut self.undetermined,
        } += 1;
    }
}

// ── The two versions ────────────────────────────────────────────

/// One version of the requirements: a file and what it imports, or every
/// file of a directory.
pub struct Version {
    pub root: PathBuf,
    pub files: Vec<ResolvedFile>,
}

/// A declaration, once per program however many files import it.
struct Decl<'a> {
    kind: DeclKind,
    name: &'a str,
    /// Relative to the root. Empty for the root itself when that is a file,
    /// so that two files of different names compare as the same place.
    file: String,
    /// As written, and with imports and enum variants resolved.
    written: &'a Declaration,
    resolved: &'a Declaration,
    names: usize,
}

/// `(file, declared name)` of a type or enum.
type TypeId = (String, String);

/// What the resolved names of one file refer to.
#[derive(Default)]
struct FileNames {
    /// Whether the file belongs to the old version.
    old: bool,
    types: BTreeMap<String, TypeId>,
    /// resolved variant → (enum, declared variant)
    variants: BTreeMap<String, (TypeId, String)>,
}

struct Index<'a> {
    decls: Vec<Decl<'a>>,
    names: Vec<FileNames>,
    root: &'a Path,
}

impl Index<'_> {
    /// How the report names a file, see [`Decl::file`].
    fn show(&self, file: &str) -> String {
        if file.is_empty() {
            let name = self.root.file_name().unwrap_or(self.root.as_os_str());
            name.to_string_lossy().into_owned()
        } else {
            file.to_string()
        }
    }
}

fn declared(d: &Declaration) -> Option<(DeclKind, &str)> {
    Some(match d {
        Declaration::Import(_) | Declaration::Example(_) => return None,
        Declaration::Intent(x) => (DeclKind::Intent, &x.name),
        Declaration::Safety(x) => (DeclKind::Safety, &x.name),
        Declaration::Theorem(x) => (DeclKind::Theorem, &x.name),
        Declaration::Goal(x) => (DeclKind::Goal, &x.name),
        Declaration::Product(x) => (DeclKind::Product, &x.name),
        Declaration::Type(x) => (DeclKind::Type, &x.name),
        Declaration::Enum(x) => (DeclKind::Enum, &x.name),
        Declaration::Function(x) => (DeclKind::Function, &x.name),
        Declaration::Axiom(x) => (DeclKind::Axiom, &x.name),
        Declaration::Coverage(x) => (DeclKind::Coverage, &x.name),
    })
}

fn index(version: &Version, old: bool) -> Index<'_> {
    let root = normalize(&version.root);
    let base: &Path = if root.extension().is_some_and(|x| x == "intent") {
        root.parent().unwrap_or(Path::new(""))
    } else {
        &root
    };
    let relative = |p: &Path| {
        if p == root {
            return String::new();
        }
        p.strip_prefix(base)
            .unwrap_or(p)
            .to_string_lossy()
            .replace('\\', "/")
    };
    let mut out = Index {
        decls: Vec::new(),
        names: Vec::new(),
        root: &version.root,
    };
    let own_files: BTreeSet<&Path> = version.files.iter().map(|f| f.path.as_path()).collect();
    for f in &version.files {
        let mut names = FileNames {
            old,
            ..Default::default()
        };
        for d in f.own_decls() {
            if let Some((DeclKind::Type | DeclKind::Enum, name)) = declared(&d.node) {
                names
                    .types
                    .insert(name.to_string(), (relative(&f.path), name.to_string()));
            }
        }
        for s in &f.foreign {
            names
                .types
                .insert(s.canonical.clone(), (relative(&s.module), s.name.clone()));
        }
        for e in &f.enums {
            let id = (relative(&e.module), e.name.clone());
            for (variant, resolved) in &e.variants {
                names
                    .variants
                    .insert(resolved.clone(), (id.clone(), variant.clone()));
            }
        }
        let names_at = out.names.len();
        out.names.push(names);

        let written = f
            .ast
            .declarations
            .iter()
            .filter(|d| !matches!(d.node, Declaration::Import(_)));
        for (w, r) in written.zip(f.own_decls()) {
            if let Some((kind, name)) = declared(&w.node) {
                out.decls.push(Decl {
                    kind,
                    name,
                    file: relative(&f.path),
                    written: &w.node,
                    resolved: &r.node,
                    names: names_at,
                });
            }
        }
        // Imported from outside the compared files: the only place it shows.
        for (s, d) in f.foreign.iter().zip(&f.program.declarations) {
            let file = relative(&s.module);
            let seen = |x: &Decl| x.file == file && x.name == s.name;
            if own_files.contains(s.module.as_path()) || out.decls.iter().any(seen) {
                continue;
            }
            if let Some((kind, _)) = declared(&d.node) {
                out.decls.push(Decl {
                    kind,
                    name: &s.name,
                    file,
                    written: &d.node,
                    resolved: &d.node,
                    names: names_at,
                });
            }
        }
    }
    out
}

/// What a declaration is recognized by across versions: its name, a goal's
/// `@id`, or being the program's one `product`.
fn identity(d: &Declaration, name: &str) -> String {
    match d {
        Declaration::Goal(g) => goal_id(g).map_or_else(|| name.to_string(), |id| format!("@{id}")),
        Declaration::Product(_) => String::new(),
        _ => name.to_string(),
    }
}

/// Pair declarations of the same kind and identity: within the same file
/// first, then wherever it is unique on both sides.
fn pair(old: &[Decl], new: &[Decl]) -> (Vec<(usize, usize)>, Vec<usize>, Vec<usize>) {
    let mut left: Vec<usize> = (0..old.len()).collect();
    let mut right: Vec<usize> = (0..new.len()).collect();
    let mut pairs = Vec::new();
    for same_file in [true, false] {
        let key = |d: &Decl| {
            let file = same_file.then(|| d.file.clone());
            (d.kind, identity(d.written, d.name), file)
        };
        let group = |ds: &[Decl], of: &[usize]| {
            let mut m: BTreeMap<_, Vec<usize>> = BTreeMap::new();
            for i in of {
                m.entry(key(&ds[*i])).or_default().push(*i);
            }
            m
        };
        let candidates = group(new, &right);
        for (k, olds) in group(old, &left) {
            if let (&[o], Some(&[n])) = (olds.as_slice(), candidates.get(&k).map(Vec::as_slice)) {
                pairs.push((o, n));
                left.retain(|i| *i != o);
                right.retain(|i| *i != n);
            }
        }
    }
    (pairs, left, right)
}

// ── One vocabulary for both versions ────────────────────────────

/// Names every type and enum variant the same way in both versions, so that
/// their clauses can share one query.
struct Vocabulary {
    /// Names declared by more than one file of a version.
    ambiguous: BTreeSet<String>,
    /// enum → variants of both versions, old ones first.
    enums: BTreeMap<String, Vec<String>>,
    renames: Vec<RenamedValue>,
}

/// The types of one version in the shared vocabulary.
#[derive(Default)]
struct Types {
    structs: BTreeMap<String, BTreeMap<String, TypeExpr>>,
    enums: BTreeMap<String, Vec<String>>,
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn variant_symbol(enum_name: &str, variant: &str) -> String {
    format!("{enum_name}__{variant}")
}

impl Vocabulary {
    fn new(old: &Index, new: &Index) -> Self {
        let mut ambiguous = BTreeSet::new();
        for side in [old, new] {
            let mut seen = BTreeSet::new();
            for d in &side.decls {
                if matches!(d.kind, DeclKind::Type | DeclKind::Enum) && !seen.insert(d.name) {
                    ambiguous.insert(d.name.to_string());
                }
            }
        }
        Vocabulary {
            ambiguous,
            enums: BTreeMap::new(),
            renames: Vec::new(),
        }
    }

    /// Recognize renamed values: the enum has as many values as before, and
    /// where a value was replaced the new name contains the old one or the
    /// other way round (`Rejected` → `DispatchRejected`). The old version
    /// then speaks of the value by its new name.
    fn assume_renames(&mut self, old: &mut Types, new: &Types) {
        for (name, olds) in &mut old.enums {
            let Some(news) = new.enums.get(name).filter(|n| n.len() == olds.len()) else {
                continue;
            };
            let before = olds.clone();
            for (o, n) in olds.iter_mut().zip(news) {
                let (a, b) = (o.to_ascii_lowercase(), n.to_ascii_lowercase());
                if news.contains(o) || before.contains(n) || !(a.contains(&b) || b.contains(&a)) {
                    continue;
                }
                self.renames.push(RenamedValue {
                    enum_name: name.clone(),
                    from: o.clone(),
                    to: n.clone(),
                });
                *o = n.clone();
            }
            let all = self.enums.entry(name.clone()).or_default();
            *all = olds.clone();
            all.extend(news.iter().filter(|v| !olds.contains(v)).cloned());
        }
    }

    /// The symbol of a value as one version declares it.
    fn value(&self, enum_name: &str, variant: &str, old: bool) -> String {
        let renamed = self
            .renames
            .iter()
            .find(|r| old && r.enum_name == enum_name && r.from == variant);
        variant_symbol(enum_name, renamed.map_or(variant, |r| &r.to))
    }

    fn type_name(&self, (file, name): &TypeId) -> String {
        if self.ambiguous.contains(name) {
            format!("{name}__{}", sanitize(file))
        } else {
            name.clone()
        }
    }

    fn ty(&self, t: &TypeExpr, names: &FileNames) -> TypeExpr {
        match t {
            TypeExpr::Named(n) => TypeExpr::Named(match names.types.get(n) {
                Some(id) => self.type_name(id),
                None => n.clone(),
            }),
            TypeExpr::Qualified(m, n) => TypeExpr::Named(format!("{m}_{n}")),
            TypeExpr::Generic(n, args) => {
                TypeExpr::Generic(n.clone(), args.iter().map(|a| self.ty(a, names)).collect())
            }
        }
    }

    fn types(&mut self, side: &Index) -> Types {
        let mut out = Types::default();
        for d in &side.decls {
            let name = self.type_name(&(d.file.clone(), d.name.to_string()));
            match d.resolved {
                Declaration::Type(t) => {
                    let fields = t.fields.iter();
                    let names = &side.names[d.names];
                    out.structs.insert(
                        name,
                        fields
                            .map(|f| (f.name.clone(), self.ty(&f.ty, names)))
                            .collect(),
                    );
                }
                Declaration::Enum(e) => {
                    // An imported enum may have renamed variants.
                    let names = &side.names[d.names];
                    let variants: Vec<String> = e
                        .variants
                        .iter()
                        .map(|v| match names.variants.get(v) {
                            Some((_, declared)) => declared.clone(),
                            None => v.clone(),
                        })
                        .collect();
                    let all = self.enums.entry(name.clone()).or_default();
                    for v in &variants {
                        if !all.contains(v) {
                            all.push(v.clone());
                        }
                    }
                    out.enums.insert(name, variants);
                }
                _ => {}
            }
        }
        out
    }

    fn expr(
        &self,
        e: &Spanned<Expr>,
        names: &FileNames,
        params: &BTreeMap<String, String>,
    ) -> Spanned<Expr> {
        self.expr_under(e, names, params, &BTreeSet::new())
    }

    fn expr_under(
        &self,
        e: &Spanned<Expr>,
        names: &FileNames,
        params: &BTreeMap<String, String>,
        bound: &BTreeSet<String>,
    ) -> Spanned<Expr> {
        rewrite(e, &|node| match node {
            Expr::Ident(n) => {
                let renamed = if bound.contains(n) {
                    n.clone()
                } else if let Some(p) = params.get(n) {
                    p.clone()
                } else if let Some((id, variant)) = names.variants.get(n) {
                    self.value(&self.type_name(id), variant, names.old)
                } else {
                    n.clone()
                };
                Some(Spanned::new(Expr::Ident(renamed), e.span.clone()))
            }
            Expr::Forall(vs, body) | Expr::Exists(vs, body) => {
                let mut inner = bound.clone();
                inner.extend(vs.iter().map(|v| v.name.clone()));
                let vars = vs
                    .iter()
                    .map(|v| TypedVar {
                        name: v.name.clone(),
                        ty: self.ty(&v.ty, names),
                    })
                    .collect();
                let body = Box::new(self.expr_under(body, names, params, &inner));
                let node = match node {
                    Expr::Forall(..) => Expr::Forall(vars, body),
                    _ => Expr::Exists(vars, body),
                };
                Some(Spanned::new(node, e.span.clone()))
            }
            // Parentheses carry no meaning; dropping them keeps texts equal.
            Expr::Paren(inner) => Some(self.expr_under(inner, names, params, bound)),
            _ => None,
        })
    }
}

const SCALARS: [&str; 3] = ["Int", "Bool", "String"];

impl Types {
    /// The type of a state path from a parameter; `None` when this version
    /// has no such path.
    fn of_path(&self, path: &str, params: &BTreeMap<String, TypeExpr>) -> Option<TypeExpr> {
        let mut segments = path.split('.');
        let mut ty = params.get(segments.next()?)?.clone();
        for s in segments {
            ty = match &ty {
                TypeExpr::Named(n) => self.structs.get(n)?.get(s)?.clone(),
                // `xs.length`
                TypeExpr::Generic(..) => TypeExpr::Named("Int".to_string()),
                TypeExpr::Qualified(..) => return None,
            };
        }
        Some(ty)
    }
}

// ── Operations ──────────────────────────────────────────────────

struct OpClause {
    kind: &'static str,
    id: String,
    label: Option<String>,
    text: String,
    else_reject: bool,
    /// In the shared vocabulary; an invariant as its proof obligation.
    expr: Spanned<Expr>,
    paths: BTreeSet<String>,
}

struct Operation {
    params: BTreeMap<String, TypeExpr>,
    clauses: Vec<OpClause>,
    /// `None` for `modifies *`.
    frame: Option<BTreeSet<String>>,
}

impl Operation {
    fn clauses(&self, precondition: bool) -> impl Iterator<Item = &OpClause> {
        self.clauses
            .iter()
            .filter(move |c| (c.kind == "require") == precondition)
    }

    fn all_of(&self, precondition: bool) -> Spanned<Expr> {
        self.clauses(precondition)
            .map(|c| c.expr.clone())
            .reduce(and)
            .unwrap_or_else(|| Spanned::new(Expr::BoolLit(true), Span::new(0, 0)))
    }
}

/// Parameters the new version merely renamed: old name → new name.
fn renamed_params(
    old: &[Param],
    new: &[Param],
    same: &dyn Fn(usize) -> bool,
) -> BTreeMap<String, String> {
    if old.len() != new.len() || !(0..old.len()).all(same) {
        return BTreeMap::new();
    }
    let has = |ps: &[Param], n: &str| ps.iter().any(|p| p.name == n);
    old.iter()
        .zip(new)
        .filter(|(o, n)| o.name != n.name && !has(new, &o.name) && !has(old, &n.name))
        .map(|(o, n)| (o.name.clone(), n.name.clone()))
        .collect()
}

fn op_params(d: &Declaration) -> &[Param] {
    match d {
        Declaration::Intent(i) => &i.params,
        Declaration::Safety(s) => &s.params,
        _ => &[],
    }
}

fn operation(
    d: &Decl,
    names: &FileNames,
    vocabulary: &Vocabulary,
    renamed: &BTreeMap<String, String>,
) -> Operation {
    let param_names: BTreeMap<String, String> = op_params(d.resolved)
        .iter()
        .map(|p| {
            let new = renamed.get(&p.name).unwrap_or(&p.name);
            (p.name.clone(), new.clone())
        })
        .collect();
    let params: BTreeMap<String, TypeExpr> = op_params(d.resolved)
        .iter()
        .map(|p| (param_names[&p.name].clone(), vocabulary.ty(&p.ty, names)))
        .collect();
    let clause = |kind: &'static str,
                  id: String,
                  label: Option<String>,
                  else_reject: bool,
                  written: &Spanned<Expr>,
                  resolved: &Spanned<Expr>| {
        let mut expr = vocabulary.expr(resolved, names, &param_names);
        if kind == "invariant" {
            expr = invariant_goal(&expr);
        }
        let mut paths = BTreeSet::new();
        collect_primed_paths(&expr, &mut paths);
        collect_unprimed_paths(&expr, &mut paths);
        paths.retain(|p| params.contains_key(p.split('.').next().unwrap_or(p)));
        OpClause {
            kind,
            id,
            label,
            text: expr_to_text(written),
            else_reject,
            expr,
            paths,
        }
    };
    let mut clauses = Vec::new();
    let mut frame = Some(BTreeSet::new());
    match (d.written, d.resolved) {
        (Declaration::Intent(w), Declaration::Intent(r)) => {
            let mut counters: BTreeMap<&str, usize> = BTreeMap::new();
            for (cw, cr) in w.clauses.iter().zip(&r.clauses) {
                let kind = cw.node.kind.keyword();
                let n = counters.entry(kind).or_default();
                clauses.push(clause(
                    kind,
                    cw.node.stable_id(&w.name, *n),
                    cw.node.label.clone(),
                    cw.node.else_reject,
                    &cw.node.expr,
                    &cr.node.expr,
                ));
                *n += 1;
            }
            frame = intent_frame(r).map(|paths| {
                paths
                    .into_iter()
                    .map(|p| match p.split_once('.') {
                        Some((root, rest)) => match param_names.get(root) {
                            Some(new) => format!("{new}.{rest}"),
                            None => p,
                        },
                        None => param_names.get(&p).cloned().unwrap_or(p),
                    })
                    .collect()
            });
        }
        (Declaration::Safety(w), Declaration::Safety(r)) => {
            for (n, (iw, ir)) in w.invariants.iter().zip(&r.invariants).enumerate() {
                let id = format!("{}/invariant[{n}]", w.name);
                clauses.push(clause("invariant", id, None, false, iw, ir));
            }
        }
        (Declaration::Theorem(w), Declaration::Theorem(r)) => {
            clauses.push(clause(
                "body",
                w.name.clone(),
                None,
                false,
                &w.body,
                &r.body,
            ));
        }
        _ => {}
    }
    Operation {
        params,
        clauses,
        frame,
    }
}

// ── Solving ─────────────────────────────────────────────────────

/// At most this many unanswered questions per operation; the rest are not
/// asked, so one hard operation cannot hold up the whole report.
const MAX_UNANSWERED: usize = 3;

struct Asker<'a> {
    shell: VerificationCondition,
    prog: Program,
    limits: &'a SolverLimits,
    unanswered: usize,
    queries: &'a mut usize,
    enums: &'a BTreeMap<String, Vec<String>>,
}

type Model = Vec<(String, String)>;

impl Asker<'_> {
    /// A model of all of `constraints`, or `None` if there is none.
    fn model(&mut self, constraints: &[Spanned<Expr>]) -> Result<Option<Model>, Reason> {
        let limit = |detail: &str| Reason {
            code: ReasonCode::SolverLimit,
            message: format!("the solver gave no answer within its limits{detail}"),
        };
        if self.unanswered >= MAX_UNANSWERED {
            return Err(limit(" for earlier questions about this declaration"));
        }
        *self.queries += 1;
        match solve_constraints_within(&self.shell, &self.prog, constraints, self.limits) {
            SatOutcome::Sat { model } => Ok(Some(model)),
            SatOutcome::Unsat => Ok(None),
            SatOutcome::Unknown { .. } => {
                self.unanswered += 1;
                Err(limit(""))
            }
            SatOutcome::Error { .. } => Err(unsupported(
                "the clauses use a form the solver encoding does not cover",
            )),
        }
    }

    /// The part of `model` about `paths`, with enum values as declared.
    fn example(&self, model: Model, paths: &BTreeSet<String>) -> Vec<StateValue> {
        let show = |v: String| {
            let declared = self.enums.iter().find_map(|(e, vs)| {
                vs.iter()
                    .find(|x| variant_symbol(e, x) == v)
                    .map(|x| x.to_string())
            });
            declared.unwrap_or(v)
        };
        crate::smt::state_values(model)
            .into_iter()
            .filter(|v| paths.contains(&v.path))
            .map(|v| StateValue {
                path: v.path,
                pre: v.pre.map(show),
                post: v.post.map(show),
            })
            .collect()
    }
}

fn unsupported(message: &str) -> Reason {
    Reason {
        code: ReasonCode::Unsupported,
        message: message.to_string(),
    }
}

/// Names of the types in `t` that are neither scalar nor enum.
fn opaque_types(t: &TypeExpr, enums: &BTreeMap<String, Vec<String>>, out: &mut BTreeSet<String>) {
    match t {
        TypeExpr::Named(n) if SCALARS.contains(&n.as_str()) || enums.contains_key(n) => {}
        TypeExpr::Named(n) => {
            out.insert(n.clone());
        }
        TypeExpr::Qualified(m, n) => {
            out.insert(format!("{m}_{n}"));
        }
        TypeExpr::Generic(_, args) => args.iter().for_each(|a| opaque_types(a, enums, out)),
    }
}

/// Forms whose encoding would mean something else than the clause does.
fn unencodable(e: &Spanned<Expr>, types: &[&Types; 2]) -> Option<Reason> {
    let found = std::cell::RefCell::new(None);
    rewrite(e, &|node| {
        match node {
            Expr::Call(name, _) => {
                *found.borrow_mut() = Some(unsupported(&format!("the clauses call `{name}`")));
            }
            Expr::Forall(vs, _) | Expr::Exists(vs, _) => {
                let is_struct = |t: &TypeExpr| matches!(t, TypeExpr::Named(n) if types.iter().any(|s| s.structs.contains_key(n)));
                if let Some(v) = vs.iter().find(|v| is_struct(&v.ty)) {
                    *found.borrow_mut() = Some(unsupported(&format!(
                        "a quantifier ranges over the struct type `{}`",
                        v.ty
                    )));
                }
            }
            _ => {}
        }
        None
    });
    found.into_inner()
}

fn list(items: &BTreeSet<&str>) -> String {
    let quoted: Vec<String> = items.iter().map(|s| format!("`{s}`")).collect();
    quoted.join(", ")
}

struct Sides<'a> {
    vocabulary: &'a Vocabulary,
    old_types: &'a Types,
    new_types: &'a Types,
}

impl Sides<'_> {
    /// Why the old and the new clauses of one part cannot share a query.
    fn incomparable(&self, o: &Operation, n: &Operation, precondition: bool) -> Option<Reason> {
        let paths = |op: &Operation| -> BTreeSet<String> {
            op.clauses(precondition)
                .flat_map(|c| c.paths.iter().cloned())
                .collect()
        };
        let (old_paths, new_paths) = (paths(o), paths(n));
        let lost: BTreeSet<&str> = old_paths
            .iter()
            .filter(|p| self.new_types.of_path(p, &n.params).is_none())
            .map(String::as_str)
            .collect();
        if !lost.is_empty() {
            let gained: BTreeSet<&str> = new_paths
                .iter()
                .filter(|p| self.old_types.of_path(p, &o.params).is_none())
                .map(String::as_str)
                .collect();
            let mut message = format!(
                "the old clauses use {}, which the new version does not have",
                list(&lost)
            );
            if !gained.is_empty() {
                message.push_str(&format!("; new there: {}", list(&gained)));
            }
            return Some(Reason {
                code: ReasonCode::FieldsChanged,
                message,
            });
        }
        // Enum values used by one side that the other version does not have.
        let missing = |op: &Operation, types: &Types| -> BTreeSet<String> {
            let mut idents = BTreeSet::new();
            for c in op.clauses(precondition) {
                collect_unprimed_paths(&c.expr, &mut idents);
            }
            self.vocabulary
                .enums
                .iter()
                .flat_map(|(e, vs)| vs.iter().map(move |v| (e, v)))
                .filter(|(e, v)| idents.contains(&variant_symbol(e, v)))
                .filter(|(e, v)| types.enums.get(*e).is_none_or(|vs| !vs.contains(v)))
                .map(|(e, v)| format!("{e}.{v}"))
                .collect()
        };
        let (gone, introduced) = (missing(o, self.new_types), missing(n, self.old_types));
        if !gone.is_empty() && !introduced.is_empty() {
            let refs = |s: &BTreeSet<String>| list(&s.iter().map(String::as_str).collect());
            return Some(Reason {
                code: ReasonCode::EnumValuesChanged,
                message: format!(
                    "{} is gone and {} is new; they may be the same value renamed",
                    refs(&gone),
                    refs(&introduced)
                ),
            });
        }
        o.clauses(precondition)
            .chain(n.clauses(precondition))
            .find_map(|c| unencodable(&c.expr, &[self.old_types, self.new_types]))
    }

    /// Every path either operation uses with its type; an error when the
    /// versions disagree about one.
    fn state(&self, o: &Operation, n: &Operation) -> Result<BTreeMap<String, TypeExpr>, Reason> {
        let mut out = BTreeMap::new();
        for p in o.clauses.iter().chain(&n.clauses).flat_map(|c| &c.paths) {
            let old = self.old_types.of_path(p, &o.params);
            let new = self.new_types.of_path(p, &n.params);
            match (old, new) {
                (Some(a), Some(b)) if a != b => {
                    return Err(Reason {
                        code: ReasonCode::TypeChanged,
                        message: format!("`{p}` was `{a}` and is now `{b}`"),
                    })
                }
                (Some(t), _) | (None, Some(t)) => {
                    out.insert(p.clone(), t);
                }
                (None, None) => return Err(unsupported(&format!("`{p}` has no known type"))),
            }
        }
        Ok(out)
    }

    fn asker<'q>(
        &'q self,
        state: BTreeMap<String, TypeExpr>,
        limits: &'q SolverLimits,
        queries: &'q mut usize,
    ) -> Asker<'q> {
        let enums = &self.vocabulary.enums;
        let mut opaque = BTreeSet::new();
        for t in state.values() {
            opaque_types(t, enums, &mut opaque);
        }
        let mut declarations: Vec<SmtDecl> = opaque.into_iter().map(SmtDecl::DeclareSort).collect();
        declarations.extend(state.into_iter().map(|(p, t)| SmtDecl::DeclareConst(p, t)));
        let span = Span::new(0, 0);
        let prog = Program {
            declarations: enums
                .iter()
                .map(|(e, vs)| {
                    let decl = EnumDecl {
                        name: e.clone(),
                        annotations: Vec::new(),
                        variants: vs.iter().map(|v| variant_symbol(e, v)).collect(),
                    };
                    Spanned::new(Declaration::Enum(decl), span.clone())
                })
                .collect(),
        };
        Asker {
            shell: VerificationCondition {
                name: "diff".to_string(),
                kind: VcKind::Intent,
                declarations,
                assumes: Vec::new(),
                goals: Vec::new(),
                safety_rules: Vec::new(),
                unsupported: None,
            },
            prog,
            limits,
            unanswered: 0,
            queries,
            enums,
        }
    }
}

fn undetermined(reason: Reason) -> Comparison {
    Comparison {
        direction: Direction::Undetermined,
        excluded: None,
        admitted: None,
        reason: Some(reason),
    }
}

fn compare_operations(
    o: &Operation,
    n: &Operation,
    sides: &Sides,
    limits: &SolverLimits,
    queries: &mut usize,
) -> OperationComparison {
    // Clauses by text; what is left over changed.
    let mut gone: Vec<&OpClause> = o.clauses.iter().collect();
    let mut came: Vec<&OpClause> = Vec::new();
    let mut reject = RejectChange::default();
    let mut note_reject = |a: &OpClause, b: &OpClause| match (a.else_reject, b.else_reject) {
        (false, true) => reject.added.push(b.id.clone()),
        (true, false) => reject.removed.push(b.id.clone()),
        _ => {}
    };
    for c in &n.clauses {
        match gone
            .iter()
            .position(|g| g.kind == c.kind && g.text == c.text)
        {
            Some(i) => note_reject(gone.remove(i), c),
            None => came.push(c),
        }
    }
    for c in &came {
        let same_label =
            |g: &&&OpClause| g.kind == c.kind && g.label.is_some() && g.label == c.label;
        if let Some(g) = gone.iter().find(same_label) {
            note_reject(g, c);
        }
    }

    let changed = |precondition: bool| {
        gone.iter()
            .chain(&came)
            .any(|c| (c.kind == "require") == precondition)
    };
    let unchanged = Comparison {
        direction: Direction::Unchanged,
        excluded: None,
        admitted: None,
        reason: None,
    };
    let mut precondition = unchanged.clone();
    let mut postcondition = unchanged;
    let mut effects: BTreeMap<*const OpClause, (ClauseEffect, Option<Vec<StateValue>>)> =
        BTreeMap::new();

    match sides.state(o, n) {
        Err(reason) => {
            if changed(true) {
                precondition = undetermined(reason.clone());
            }
            if changed(false) {
                postcondition = undetermined(reason);
            }
        }
        Ok(state) => {
            let mut asker = sides.asker(state, limits, queries);
            for pre in [true, false] {
                if !changed(pre) {
                    continue;
                }
                let part = PartQuery {
                    gone: gone
                        .iter()
                        .filter(|c| (c.kind == "require") == pre)
                        .copied()
                        .collect(),
                    came: came
                        .iter()
                        .filter(|c| (c.kind == "require") == pre)
                        .copied()
                        .collect(),
                    old: o.all_of(pre),
                    new: n.all_of(pre),
                    context: if pre {
                        Vec::new()
                    } else {
                        vec![o.all_of(true), n.all_of(true)]
                    },
                    stricter: if pre {
                        Direction::Tighter
                    } else {
                        Direction::Stronger
                    },
                    laxer: if pre {
                        Direction::Looser
                    } else {
                        Direction::Weaker
                    },
                };
                let blocked = sides.incomparable(o, n, pre).or_else(|| {
                    // The preconditions are part of the postcondition's query.
                    part.context
                        .iter()
                        .find_map(|e| unencodable(e, &[sides.old_types, sides.new_types]))
                });
                let result = match blocked {
                    Some(reason) => undetermined(reason),
                    None => part.compare(&mut asker, &mut effects),
                };
                if pre {
                    precondition = result;
                } else {
                    postcondition = result;
                }
            }
        }
    }

    let row = |change: ChangeKind, c: &OpClause| {
        let (effect, example) = effects
            .get(&(c as *const OpClause))
            .cloned()
            .unwrap_or((ClauseEffect::Undetermined, None));
        ClauseChange {
            change,
            id: c.id.clone(),
            clause_kind: c.kind,
            text: c.text.clone(),
            else_reject: c.else_reject,
            effect,
            example,
        }
    };
    let clauses = gone
        .iter()
        .map(|c| row(ChangeKind::Removed, c))
        .chain(came.iter().map(|c| row(ChangeKind::Added, c)))
        .collect();
    OperationComparison {
        precondition,
        postcondition,
        clauses,
        reject,
        frame: compare_frames(o, n),
    }
}

struct PartQuery<'a> {
    gone: Vec<&'a OpClause>,
    came: Vec<&'a OpClause>,
    old: Spanned<Expr>,
    new: Spanned<Expr>,
    /// What holds anyway: both preconditions, for the postcondition.
    context: Vec<Spanned<Expr>>,
    stricter: Direction,
    laxer: Direction,
}

impl PartQuery<'_> {
    fn compare(
        &self,
        asker: &mut Asker,
        effects: &mut BTreeMap<*const OpClause, (ClauseEffect, Option<Vec<StateValue>>)>,
    ) -> Comparison {
        if !self.context.is_empty() {
            match asker.model(&self.context) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    return undetermined(Reason {
                        code: ReasonCode::NoCommonState,
                        message: "no state satisfies both the old and the new precondition"
                            .to_string(),
                    })
                }
                Err(reason) => return undetermined(reason),
            }
        }
        let paths: BTreeSet<String> = self
            .gone
            .iter()
            .chain(&self.came)
            .flat_map(|c| c.paths.iter().cloned())
            .collect();
        let mut only = |holds: &Spanned<Expr>, fails: &Spanned<Expr>, shown: &BTreeSet<String>| {
            let mut cs = self.context.clone();
            cs.push(holds.clone());
            cs.push(negate(fails));
            let model = asker.model(&cs)?;
            Ok::<_, Reason>(model.map(|m| asker.example(m, shown)))
        };
        let (excluded, admitted) = match (
            only(&self.old, &self.new, &paths),
            only(&self.new, &self.old, &paths),
        ) {
            (Ok(e), Ok(a)) => (e, a),
            (Err(reason), _) | (_, Err(reason)) => return undetermined(reason),
        };
        let rows = self
            .gone
            .iter()
            .map(|c| (*c, &self.new))
            .chain(self.came.iter().map(|c| (*c, &self.old)));
        for (c, other) in rows {
            let effect = match only(other, &c.expr, &c.paths) {
                Ok(None) => (ClauseEffect::Implied, None),
                Ok(Some(example)) => (ClauseEffect::ChangesBehavior, Some(example)),
                Err(_) => (ClauseEffect::Undetermined, None),
            };
            effects.insert(c as *const OpClause, effect);
        }
        let mut reason = None;
        if self.laxer == Direction::Weaker && excluded.is_none() && admitted.is_some() {
            let mut old = self.context.clone();
            old.push(self.old.clone());
            if let Ok(None) = asker.model(&old) {
                reason = Some(Reason {
                    code: ReasonCode::OldContradictory,
                    message: "the old postcondition contradicted itself and allowed no outcome"
                        .to_string(),
                });
            }
        }
        Comparison {
            direction: match (&excluded, &admitted) {
                (None, None) => Direction::Equivalent,
                (Some(_), None) => self.stricter,
                (None, Some(_)) => self.laxer,
                (Some(_), Some(_)) => Direction::Mixed,
            },
            excluded,
            admitted,
            reason,
        }
    }
}

fn compare_frames(o: &Operation, n: &Operation) -> FrameChange {
    let all = || vec!["*".to_string()];
    match (&o.frame, &n.frame) {
        (None, None) => FrameChange::default(),
        (Some(_), None) => FrameChange {
            added: all(),
            unconstrained: all(),
            ..Default::default()
        },
        (None, Some(_)) => FrameChange {
            removed: all(),
            ..Default::default()
        },
        (Some(a), Some(b)) => {
            let mut ensured = BTreeSet::new();
            for c in n.clauses.iter().filter(|c| c.kind == "ensure") {
                collect_primed_paths(&c.expr, &mut ensured);
            }
            let added: Vec<String> = b.difference(a).cloned().collect();
            FrameChange {
                unconstrained: added
                    .iter()
                    .filter(|p| !ensured.contains(*p))
                    .cloned()
                    .collect(),
                added,
                removed: a.difference(b).cloned().collect(),
            }
        }
    }
}

// ── Other declarations ──────────────────────────────────────────

/// What a declaration says, as labelled lines.
fn lines(d: &Declaration) -> Vec<String> {
    let texts = |label: &str, xs: &[Spanned<Expr>]| -> Vec<String> {
        xs.iter()
            .map(|x| format!("{label}: {}", expr_to_text(x)))
            .collect()
    };
    match d {
        Declaration::Import(_) | Declaration::Example(_) => Vec::new(),
        Declaration::Intent(i) => i
            .clauses
            .iter()
            .map(|c| {
                format!(
                    "{}: {}{}",
                    c.node.kind.keyword(),
                    expr_to_text(&c.node.expr),
                    if c.node.else_reject {
                        " else reject"
                    } else {
                        ""
                    }
                )
            })
            .collect(),
        Declaration::Safety(s) => texts("invariant", &s.invariants),
        Declaration::Theorem(t) => texts("body", std::slice::from_ref(&t.body)),
        Declaration::Axiom(a) => texts("body", std::slice::from_ref(&a.body)),
        Declaration::Goal(g) => {
            let mut out: Vec<String> = g
                .realized_by
                .iter()
                .map(|r| format!("realized_by: {r}"))
                .collect();
            out.extend(g.rationale.iter().map(|t| format!("rationale: {t}")));
            out.extend(g.measure.iter().map(|t| format!("measure: {t}")));
            out.extend(g.stakeholder.iter().map(|t| format!("stakeholder: {t}")));
            if let Some(m) = goal_mark(g) {
                out.push(format!("{}: {}", m.kind, m.group.unwrap_or_default()));
            }
            out
        }
        Declaration::Product(p) => {
            let mut out: Vec<String> = p.summary.iter().map(|t| format!("summary: {t}")).collect();
            out.extend(p.capabilities.iter().enumerate().map(|(i, c)| {
                let text = c.node.description.as_deref().unwrap_or_default();
                format!("capability {}: {} {text}", i + 1, c.node.name)
            }));
            out
        }
        Declaration::Coverage(c) => c
            .dimensions
            .iter()
            .map(|d| {
                let values: Vec<String> = d.values.iter().map(expr_to_text).collect();
                format!("dimension: {}={}", d.name, values.join("|"))
            })
            .collect(),
        Declaration::Type(t) => t
            .fields
            .iter()
            .map(|f| format!("field: {}: {}", f.name, f.ty))
            .collect(),
        Declaration::Enum(e) => e.variants.iter().map(|v| format!("variant: {v}")).collect(),
        Declaration::Function(f) => {
            let params: Vec<String> = f
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, p.ty))
                .collect();
            vec![
                format!("signature: ({}) -> {}", params.join(", "), f.return_type),
                format!("body: {}", expr_to_text(&f.body)),
            ]
        }
    }
}

/// `-` lines, then `+` lines, in declaration order.
fn line_changes(old: &[String], new: &[String]) -> Vec<String> {
    let minus = old.iter().filter(|l| !new.contains(l));
    let plus = new.iter().filter(|l| !old.contains(l));
    minus
        .map(|l| format!("- {l}"))
        .chain(plus.map(|l| format!("+ {l}")))
        .collect()
}

// ── Diff ────────────────────────────────────────────────────────

pub fn diff(old: &Version, new: &Version, limits: &SolverLimits) -> DiffReport {
    let (old_index, new_index) = (index(old, true), index(new, false));
    let mut vocabulary = Vocabulary::new(&old_index, &new_index);
    let mut old_types = vocabulary.types(&old_index);
    let new_types = vocabulary.types(&new_index);
    vocabulary.assume_renames(&mut old_types, &new_types);
    let sides = Sides {
        vocabulary: &vocabulary,
        old_types: &old_types,
        new_types: &new_types,
    };
    let (pairs, removed, added) = pair(&old_index.decls, &new_index.decls);
    let mut queries = 0;
    let mut changes = Vec::new();
    let mut moved = Vec::new();

    for (o, n) in pairs {
        let (o, n) = (&old_index.decls[o], &new_index.decls[n]);
        let mut details = line_changes(&lines(o.written), &lines(n.written));
        if o.name != n.name {
            details.insert(0, format!("- name: {}", o.name));
            details.insert(1, format!("+ name: {}", n.name));
        }
        let mut comparison = None;
        if o.kind.is_operation() {
            let (on, nn) = (&old_index.names[o.names], &new_index.names[n.names]);
            let (op, np) = (op_params(o.resolved), op_params(n.resolved));
            let renamed = renamed_params(op, np, &|i| {
                vocabulary.ty(&op[i].ty, on) == vocabulary.ty(&np[i].ty, nn)
            });
            let oo = operation(o, on, &vocabulary, &renamed);
            let no = operation(n, nn, &vocabulary, &BTreeMap::new());
            let frame = compare_frames(&oo, &no);
            details.extend(frame.removed.iter().map(|p| format!("- modifies: {p}")));
            details.extend(frame.added.iter().map(|p| format!("+ modifies: {p}")));
            if !details.is_empty() {
                comparison = Some(compare_operations(&oo, &no, &sides, limits, &mut queries));
            }
        }
        if details.is_empty() {
            if o.file != n.file {
                moved.push(Moved {
                    decl_kind: n.kind,
                    name: n.name.to_string(),
                    from: old_index.show(&o.file),
                    to: new_index.show(&n.file),
                });
            }
            continue;
        }
        let breaking = comparison.as_ref().is_some_and(|c| {
            c.precondition.direction.may_break()
                || c.postcondition.direction.may_break()
                || !c.reject.removed.is_empty()
                || !c.frame.unconstrained.is_empty()
        });
        changes.push(Change {
            kind: ChangeKind::Modified,
            decl_kind: n.kind,
            name: n.name.to_string(),
            file: new_index.show(&n.file),
            potentially_breaking: breaking,
            details,
            goals: None,
            comparison,
        });
    }
    for (kind, sign, side, which) in [
        (ChangeKind::Removed, "-", &old_index, removed),
        (ChangeKind::Added, "+", &new_index, added),
    ] {
        changes.extend(which.into_iter().map(|i| {
            let d = &side.decls[i];
            Change {
                kind,
                decl_kind: d.kind,
                name: d.name.to_string(),
                file: side.show(&d.file),
                potentially_breaking: kind == ChangeKind::Removed,
                details: lines(d.written)
                    .iter()
                    .map(|l| format!("{sign} {l}"))
                    .collect(),
                goals: None,
                comparison: None,
            }
        }));
    }
    let order = |c: &Change| (c.decl_kind, c.name.clone(), c.file.clone());
    changes.sort_by_key(order);
    moved.sort_by(|a, b| (a.decl_kind, &a.name, &a.to).cmp(&(b.decl_kind, &b.name, &b.to)));

    let (goals, unclaimed_operations) = by_goal(&old_index, &new_index, &mut changes);
    let summary = summarize(&changes, moved.len(), queries);
    DiffReport {
        goals,
        unclaimed_operations,
        changes,
        moved,
        assumed_renames: vocabulary.renames.clone(),
        summary,
    }
}

/// Group the changed operations under the goals they realize, in the order
/// the goals are declared, removed goals last.
fn by_goal(old: &Index, new: &Index, changes: &mut [Change]) -> (Vec<GoalChanges>, Vec<String>) {
    fn goals<'a>(side: &'a Index) -> impl Iterator<Item = &'a GoalDecl> {
        side.decls.iter().filter_map(|d| match d.written {
            Declaration::Goal(g) => Some(g),
            _ => None,
        })
    }
    let status: BTreeMap<String, GoalChange> = changes
        .iter()
        .filter(|c| c.decl_kind == DeclKind::Goal)
        .map(|c| {
            let change = match c.kind {
                ChangeKind::Added => GoalChange::Added,
                ChangeKind::Removed => GoalChange::Removed,
                ChangeKind::Modified => GoalChange::Modified,
            };
            (c.name.clone(), change)
        })
        .collect();
    let mut all: Vec<(&GoalDecl, BTreeSet<&str>)> = Vec::new();
    for g in goals(new).chain(goals(old)) {
        let realizers = g.realized_by.iter().map(String::as_str);
        let same = |seen: &GoalDecl| match (goal_id(seen), goal_id(g)) {
            (Some(a), Some(b)) => a == b,
            _ => seen.name == g.name,
        };
        match all.iter_mut().find(|(seen, _)| same(seen)) {
            // An operation dropped from a goal still shows under it.
            Some((_, ops)) => ops.extend(realizers),
            None => all.push((g, realizers.collect())),
        }
    }
    let mut out = Vec::new();
    for (g, realizers) in &all {
        let operations: Vec<String> = changes
            .iter()
            .filter(|c| c.decl_kind.is_operation() && realizers.contains(c.name.as_str()))
            .map(|c| c.name.clone())
            .collect();
        let change = status
            .get(&g.name)
            .copied()
            .unwrap_or(GoalChange::Unchanged);
        if operations.is_empty() && change == GoalChange::Unchanged {
            continue;
        }
        let (kind, group) = goal_mark(g).map_or((None, None), |m| (Some(m.kind), m.group));
        out.push(GoalChanges {
            id: goal_id(g),
            name: g.name.clone(),
            kind,
            group,
            change,
            operations,
        });
    }
    let mut unclaimed = Vec::new();
    for c in changes.iter_mut().filter(|c| c.decl_kind.is_operation()) {
        let of: Vec<String> = out
            .iter()
            .filter(|g| g.operations.contains(&c.name))
            .map(|g| g.name.clone())
            .collect();
        if of.is_empty() {
            unclaimed.push(c.name.clone());
        }
        c.goals = Some(of);
    }
    (out, unclaimed)
}

fn summarize(changes: &[Change], moved: usize, solver_queries: usize) -> DiffSummary {
    let count = |k: ChangeKind| changes.iter().filter(|c| c.kind == k).count();
    let mut ops = OperationSummary::default();
    for change in changes {
        let Some(c) = &change.comparison else {
            continue;
        };
        ops.compared += 1;
        ops.equivalent += usize::from(!change.changes_meaning());
        let parts = [&c.precondition, &c.postcondition];
        ops.undetermined +=
            usize::from(parts.iter().any(|p| p.direction == Direction::Undetermined));
        let unanswered = parts
            .iter()
            .filter(|p| p.direction == Direction::Undetermined);
        for reason in unanswered.filter_map(|p| p.reason.as_ref()) {
            *ops.undetermined_reasons.entry(reason.code).or_default() += 1;
        }
        ops.precondition.count(c.precondition.direction);
        ops.postcondition.count(c.postcondition.direction);
        ops.reject_added += c.reject.added.len();
        ops.reject_removed += c.reject.removed.len();
    }
    DiffSummary {
        added: count(ChangeKind::Added),
        removed: count(ChangeKind::Removed),
        modified: count(ChangeKind::Modified),
        moved,
        potentially_breaking: changes.iter().filter(|c| c.potentially_breaking).count(),
        operations: ops,
        solver_queries,
    }
}

// ── Impact ──────────────────────────────────────────────────────

/// RFC B4: what a diff reaches: goals whose operations changed meaning or
/// disappeared, coverage dimensions their clauses mention.
#[derive(Debug, Clone, Serialize)]
pub struct ImpactReport {
    pub diff: DiffReport,
    pub affected_goals: Vec<String>,
    pub affected_coverages: Vec<String>,
}

pub fn impact(old: &Version, new: &Version, limits: &SolverLimits) -> ImpactReport {
    let report = diff(old, new, limits);
    let touched: BTreeSet<&str> = report
        .changes
        .iter()
        .filter(|c| c.decl_kind.is_operation() && c.kind != ChangeKind::Added)
        .filter(|c| c.changes_meaning())
        .map(|c| c.name.as_str())
        .collect();
    let (old_index, new_index) = (index(old, true), index(new, false));
    let touched_texts: Vec<String> = old_index
        .decls
        .iter()
        .filter(|d| touched.contains(d.name))
        .filter_map(|d| match d.written {
            Declaration::Intent(i) => Some(i),
            _ => None,
        })
        .flat_map(|i| i.clauses.iter().map(|c| expr_to_text(&c.node.expr)))
        .collect();
    let mut affected_goals = Vec::new();
    let mut affected_coverages = Vec::new();
    for d in &new_index.decls {
        match d.written {
            Declaration::Goal(g) if g.realized_by.iter().any(|r| touched.contains(r.as_str())) => {
                affected_goals.push(g.name.clone());
            }
            Declaration::Coverage(c) => {
                let mut values = c.dimensions.iter().flat_map(|d| &d.values);
                if values.any(|v| {
                    let v = expr_to_text(v);
                    touched_texts.iter().any(|t| t.contains(&v))
                }) {
                    affected_coverages.push(c.name.clone());
                }
            }
            _ => {}
        }
    }
    ImpactReport {
        affected_goals,
        affected_coverages,
        diff: report,
    }
}
