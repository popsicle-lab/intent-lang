//! State machines read off the clauses: which operation moves a
//! `@lifecycle` field from which state to which.
//!
//! A machine is one field of one type (`Ticket.status`), not one enum: two
//! types may share an enum and still have separate lives. Everything here is
//! derived from the AST. What the clauses do not say is reported with the
//! reason instead of being filled in, and an edge says only that the clauses
//! allow the move, not that its conditions can be met.

use std::collections::{BTreeMap, BTreeSet};

use crate::ast::*;

/// A set of variants of the lifecycle enum.
pub type States = BTreeSet<String>;

/// The states an operation can start from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Exactly these, from the clauses in `clauses`.
    States(States),
    /// No `require` mentions the field: the operation creates the entity, or
    /// applies in every state.
    Unmentioned,
    /// A `require` mentions the field in a way that does not reduce to a set
    /// of states. `mentioned` are the states it names.
    Undetermined { mentioned: States, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    State(String),
    /// The operation may change the field and no clause says to what.
    Undetermined(String),
}

/// One way an operation sets a lifecycle field.
#[derive(Debug, Clone)]
pub struct Move {
    pub source: Source,
    pub target: Target,
    /// What must hold beside the source state, when the `ensure` is
    /// conditional.
    pub condition: Option<Spanned<Expr>>,
    /// Indexes into the intent's clauses.
    pub source_clauses: Vec<usize>,
    pub target_clauses: Vec<usize>,
}

/// The moves of one operation along one state path.
#[derive(Debug, Clone)]
pub struct PathMoves {
    /// `t.status`
    pub path: String,
    /// Type owning the field, and the field.
    pub owner: String,
    pub field: String,
    pub enum_name: String,
    pub moves: Vec<Move>,
}

/// Every lifecycle field an intent's parameters reach, with its moves.
/// `program` provides the types; names must be resolved.
pub fn lifecycle_moves(program: &Program, intent: &IntentDecl) -> Vec<PathMoves> {
    let mut structs: BTreeMap<&str, &TypeDecl> = BTreeMap::new();
    let mut enums: BTreeMap<&str, &EnumDecl> = BTreeMap::new();
    for d in &program.declarations {
        match &d.node {
            Declaration::Type(t) => {
                structs.insert(&t.name, t);
            }
            Declaration::Enum(e) if e.is_lifecycle() => {
                enums.insert(&e.name, e);
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for p in &intent.params {
        let mut visited = Vec::new();
        fields(
            &p.name,
            &p.ty,
            &structs,
            &mut visited,
            &mut |path, owner, f| {
                let TypeExpr::Named(ty) = &f.ty else { return };
                let Some(e) = enums.get(ty.as_str()) else {
                    return;
                };
                let cx = Cx {
                    path,
                    variants: &e.variants,
                };
                out.push(PathMoves {
                    path: path.to_string(),
                    owner: owner.to_string(),
                    field: f.name.clone(),
                    enum_name: e.name.clone(),
                    moves: cx.moves(intent),
                });
            },
        );
    }
    out
}

/// Visit every field reachable from a value of type `ty`, through nested
/// structs but not around a recursive type.
fn fields<'a>(
    path: &str,
    ty: &TypeExpr,
    structs: &BTreeMap<&str, &'a TypeDecl>,
    visited: &mut Vec<&'a str>,
    f: &mut dyn FnMut(&str, &str, &Field),
) {
    let TypeExpr::Named(name) = ty else { return };
    let Some(t) = structs.get(name.as_str()) else {
        return;
    };
    if visited.contains(&t.name.as_str()) {
        return;
    }
    visited.push(&t.name);
    for field in &t.fields {
        let inner = format!("{path}.{}", field.name);
        f(&inner, &t.name, field);
        fields(&inner, &field.ty, structs, visited, f);
    }
    visited.pop();
}

struct Cx<'a> {
    path: &'a str,
    variants: &'a [String],
}

/// What an expression says about the field: the set it restricts it to, or
/// nothing (`None`).
type Restriction = Option<States>;

/// One `field' == …` with the conditions it stands under.
struct Assignment {
    guards: Vec<Spanned<Expr>>,
    to: Vec<Option<String>>,
    keeps: bool,
}

impl Cx<'_> {
    fn moves(&self, intent: &IntentDecl) -> Vec<Move> {
        let all: States = self.variants.iter().cloned().collect();
        let mut source = Source::Unmentioned;
        let mut source_clauses = Vec::new();
        for (i, c) in intent.clauses.iter().enumerate() {
            if c.node.kind != ClauseKind::Require || !self.mentions(&c.node.expr, false) {
                continue;
            }
            source_clauses.push(i);
            let restricted = self.restrict(&c.node.expr, true);
            source = match (source, restricted) {
                (Source::Unmentioned, Some(s)) => Source::States(s),
                (Source::States(a), Some(b)) => Source::States(&a & &b),
                (Source::Undetermined { .. } | Source::States(_), None)
                | (Source::Unmentioned, None)
                | (Source::Undetermined { .. }, Some(_)) => Source::Undetermined {
                    mentioned: self.named_states(intent, false),
                    reason: "a require mentions the state together with other conditions, \
                             so it does not name the states the operation starts from"
                        .to_string(),
                },
            };
        }

        let mut out: Vec<Move> = Vec::new();
        for (i, c) in intent.clauses.iter().enumerate() {
            if c.node.kind != ClauseKind::Ensure {
                continue;
            }
            let mut found = Vec::new();
            self.assignments(&c.node.expr, &mut Vec::new(), &mut found);
            for a in found {
                // The guards narrow the source; what they say beyond that is
                // the condition of the edge.
                let mut from = source.clone();
                let mut rest: Vec<Spanned<Expr>> = Vec::new();
                for g in &a.guards {
                    for part in conjuncts(g) {
                        let r = self
                            .mentions(part, false)
                            .then(|| self.restrict(part, true))
                            .flatten();
                        match r {
                            Some(s) => {
                                from = match from {
                                    Source::States(f) => Source::States(&f & &s),
                                    _ => Source::States(s),
                                }
                            }
                            None => rest.push(part.clone()),
                        }
                    }
                }
                if matches!(&from, Source::States(s) if s.is_empty()) {
                    continue;
                }
                let condition = rest.into_iter().reduce(and);
                if a.keeps {
                    let Source::States(states) = &from else {
                        continue;
                    };
                    for s in states {
                        out.push(Move {
                            source: Source::States([s.clone()].into()),
                            target: Target::State(s.clone()),
                            condition: condition.clone(),
                            source_clauses: source_clauses.clone(),
                            target_clauses: vec![i],
                        });
                    }
                    continue;
                }
                for to in &a.to {
                    let target = match to {
                        Some(v) => Target::State(v.clone()),
                        None => Target::Undetermined(
                            "the new state is given by an expression, not by name".to_string(),
                        ),
                    };
                    out.push(Move {
                        source: from.clone(),
                        target,
                        condition: condition.clone(),
                        source_clauses: source_clauses.clone(),
                        target_clauses: vec![i],
                    });
                }
            }
        }
        if out.is_empty() && self.may_change(intent) {
            out.push(Move {
                source: match source {
                    Source::Unmentioned => Source::States(all),
                    s => s,
                },
                target: Target::Undetermined(
                    "the operation may change the state, but no ensure names the new one"
                        .to_string(),
                ),
                condition: None,
                source_clauses,
                target_clauses: intent
                    .clauses
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        c.node.kind == ClauseKind::Ensure && self.mentions(&c.node.expr, true)
                    })
                    .map(|(i, _)| i)
                    .collect(),
            });
        }
        out
    }

    /// Listed in `modifies`, or primed in an `ensure` without one.
    fn may_change(&self, intent: &IntentDecl) -> bool {
        match &intent.modifies {
            // `modifies *` gives up on saying what changes.
            Some(ModifiesSpec::Wildcard) => false,
            Some(ModifiesSpec::Paths(ps)) => ps
                .iter()
                .any(|p| path_of(&p.node).as_deref() == Some(self.path)),
            None => intent
                .clauses
                .iter()
                .any(|c| c.node.kind == ClauseKind::Ensure && self.mentions(&c.node.expr, true)),
        }
    }

    fn named_states(&self, intent: &IntentDecl, primed: bool) -> States {
        let mut out = States::new();
        for c in &intent.clauses {
            if c.node.kind == ClauseKind::Require {
                walk(&c.node.expr.node, &mut |e| {
                    if let Some((true, v)) = self.comparison(e, primed) {
                        out.insert(v.to_string());
                    }
                });
            }
        }
        out
    }

    /// `path == V` or `path != V` as (is equality, V).
    fn comparison<'e>(&self, e: &'e Expr, primed: bool) -> Option<(bool, &'e str)> {
        let Expr::BinOp(l, op @ (BinOp::Eq | BinOp::Neq), r) = e else {
            return None;
        };
        for (path, value) in [(l, r), (r, l)] {
            if self.is_path(&path.node, primed) {
                if let Expr::Ident(v) = strip(&value.node) {
                    if self.variants.contains(v) {
                        return Some((*op == BinOp::Eq, v));
                    }
                }
            }
        }
        None
    }

    fn is_path(&self, e: &Expr, primed: bool) -> bool {
        match strip(e) {
            Expr::Prime(inner) if primed => path_of(&inner.node).as_deref() == Some(self.path),
            e if !primed => path_of(e).as_deref() == Some(self.path),
            _ => false,
        }
    }

    fn mentions(&self, e: &Spanned<Expr>, primed: bool) -> bool {
        let mut found = false;
        walk(&e.node, &mut |x| found |= self.is_path(x, primed));
        found
    }

    /// The states in which `e` (or `!e`) can hold. `None` when it can hold in
    /// any, or that cannot be told.
    fn restrict(&self, e: &Spanned<Expr>, positive: bool) -> Restriction {
        match strip(&e.node) {
            Expr::UnaryOp(UnaryOp::Not, x) => self.restrict(x, !positive),
            Expr::BinOp(l, op @ (BinOp::And | BinOp::Or | BinOp::Implies), r) => {
                let a = self.restrict(l, positive != (*op == BinOp::Implies));
                let b = self.restrict(r, positive);
                if positive == (*op == BinOp::And) {
                    match (a, b) {
                        (Some(a), Some(b)) => Some(&a & &b),
                        (a, b) => a.or(b),
                    }
                } else {
                    Some(&a? | &b?)
                }
            }
            x => {
                let (equal, v) = self.comparison(x, false)?;
                Some(
                    self.variants
                        .iter()
                        .filter(|w| (*w == v) == (equal == positive))
                        .cloned()
                        .collect(),
                )
            }
        }
    }

    fn assignments(
        &self,
        e: &Spanned<Expr>,
        guards: &mut Vec<Spanned<Expr>>,
        out: &mut Vec<Assignment>,
    ) {
        match strip(&e.node) {
            Expr::BinOp(l, BinOp::And, r) => {
                self.assignments(l, guards, out);
                self.assignments(r, guards, out);
            }
            Expr::BinOp(l, BinOp::Implies, r) => {
                guards.push((**l).clone());
                self.assignments(r, guards, out);
                guards.pop();
            }
            // One of several states, without saying which.
            Expr::BinOp(_, BinOp::Or, _) => {
                if let Some(to) = self.alternatives(e) {
                    out.push(Assignment {
                        guards: guards.clone(),
                        to: to.into_iter().map(Some).collect(),
                        keeps: false,
                    });
                }
            }
            Expr::BinOp(l, BinOp::Eq, r) => {
                for (path, value) in [(l, r), (r, l)] {
                    if self.is_path(&path.node, true) {
                        self.values(value, guards, out);
                        return;
                    }
                }
            }
            _ => {}
        }
    }

    fn values(
        &self,
        value: &Spanned<Expr>,
        guards: &mut Vec<Spanned<Expr>>,
        out: &mut Vec<Assignment>,
    ) {
        let mut push = |to, keeps| {
            out.push(Assignment {
                guards: guards.clone(),
                to,
                keeps,
            })
        };
        match strip(&value.node) {
            Expr::Ident(v) if self.variants.contains(v) => push(vec![Some(v.clone())], false),
            Expr::IfThenElse(c, t, f) => {
                guards.push((**c).clone());
                self.values(t, guards, out);
                guards.pop();
                guards.push(not(c));
                self.values(f, guards, out);
                guards.pop();
            }
            e if self.is_path(e, false) => push(Vec::new(), true),
            _ => push(vec![None], false),
        }
    }

    fn alternatives(&self, e: &Spanned<Expr>) -> Option<Vec<String>> {
        match strip(&e.node) {
            Expr::BinOp(l, BinOp::Or, r) => {
                let mut a = self.alternatives(l)?;
                a.extend(self.alternatives(r)?);
                Some(a)
            }
            x => match self.comparison(x, true)? {
                (true, v) => Some(vec![v.to_string()]),
                _ => None,
            },
        }
    }
}

fn strip(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(inner) => strip(&inner.node),
        e => e,
    }
}

fn path_of(e: &Expr) -> Option<String> {
    match strip(e) {
        Expr::Ident(n) => Some(n.clone()),
        Expr::FieldAccess(b, f) => Some(format!("{}.{f}", path_of(&b.node)?)),
        _ => None,
    }
}

fn conjuncts(e: &Spanned<Expr>) -> Vec<&Spanned<Expr>> {
    match &e.node {
        Expr::Paren(inner) => conjuncts(inner),
        Expr::BinOp(l, BinOp::And, r) => {
            let mut out = conjuncts(l);
            out.extend(conjuncts(r));
            out
        }
        _ => vec![e],
    }
}

fn and(l: Spanned<Expr>, r: Spanned<Expr>) -> Spanned<Expr> {
    let span = l.span.merge(&r.span);
    Spanned::new(Expr::BinOp(Box::new(l), BinOp::And, Box::new(r)), span)
}

fn not(e: &Spanned<Expr>) -> Spanned<Expr> {
    Spanned::new(
        Expr::UnaryOp(UnaryOp::Not, Box::new(e.clone())),
        e.span.clone(),
    )
}

/// Visit `e` and its subexpressions; a primed path is visited whole.
fn walk(e: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(e);
    match e {
        Expr::Prime(_)
        | Expr::IntLit(_)
        | Expr::BoolLit(_)
        | Expr::StringLit(_)
        | Expr::Ident(_) => {}
        Expr::FieldAccess(b, _) | Expr::UnaryOp(_, b) | Expr::Paren(b) => walk(&b.node, f),
        Expr::Forall(_, b) | Expr::Exists(_, b) => walk(&b.node, f),
        Expr::Index(a, b) | Expr::BinOp(a, _, b) => {
            walk(&a.node, f);
            walk(&b.node, f);
        }
        Expr::IfThenElse(a, b, c) => {
            for x in [a, b, c] {
                walk(&x.node, f);
            }
        }
        Expr::Call(_, args) => args.iter().for_each(|a| walk(&a.node, f)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moves(clauses: &str) -> Vec<(Vec<String>, String, bool)> {
        let src = format!(
            "@lifecycle enum S {{ A, B, C }}\ntype T {{ s: S  ok: Bool  n: Int }}\n\
             intent I(t: T) {{\n{clauses}\n}}"
        );
        let prog = crate::parse(&src).unwrap();
        let Declaration::Intent(i) = &prog.declarations[2].node else {
            panic!()
        };
        let paths = lifecycle_moves(&prog, i);
        assert_eq!(paths.len(), 1);
        paths[0]
            .moves
            .iter()
            .map(|m| {
                let from = match &m.source {
                    Source::States(s) => s.iter().cloned().collect(),
                    Source::Unmentioned => vec!["*".to_string()],
                    Source::Undetermined { mentioned, .. } => {
                        mentioned.iter().map(|s| format!("{s}?")).collect()
                    }
                };
                let to = match &m.target {
                    Target::State(s) => s.clone(),
                    Target::Undetermined(_) => "?".to_string(),
                };
                (from, to, m.condition.is_some())
            })
            .collect()
    }

    #[test]
    fn moves_follow_the_clauses() {
        type Expected<'a> = &'a [(&'a [&'a str], &'a str, bool)];
        let cases: [(&str, &str, Expected); 14] = [
            ("plain", "require t.s == A\n ensure t.s' == B", &[(&["A"], "B", false)]),
            (
                "several sources",
                "require t.s == A || t.s == B\n ensure t.s' == C",
                &[(&["A", "B"], "C", false)],
            ),
            (
                "all but one",
                "require t.s != C && t.ok\n ensure t.s' == C",
                &[(&["A", "B"], "C", false)],
            ),
            (
                "negation",
                "require !(t.s == A || t.s == C)\n ensure t.s' == A",
                &[(&["B"], "A", false)],
            ),
            ("creation", "require t.ok\n ensure t.s' == A", &[(&["*"], "A", false)]),
            (
                "conditional",
                "require t.s != C\n ensure (t.s == A && t.ok) ==> t.s' == B\n ensure t.s == B ==> t.s' == C",
                &[(&["A"], "B", true), (&["B"], "C", false)],
            ),
            (
                "if then else",
                "require t.s == A\n ensure t.s' == if t.ok then B else C",
                &[(&["A"], "B", true), (&["A"], "C", true)],
            ),
            ("self loop", "require t.s == A\n ensure t.s' == A", &[(&["A"], "A", false)]),
            (
                "keeps its state",
                "require t.s == A || t.s == B\n ensure t.s' == t.s",
                &[(&["A"], "A", false), (&["B"], "B", false)],
            ),
            (
                "either of two",
                "require t.s == A\n ensure t.s' == B || t.s' == C",
                &[(&["A"], "B", false), (&["A"], "C", false)],
            ),
            (
                "source mixed with something else",
                "require t.s == A || t.ok\n ensure t.s' == B",
                &[(&["A?"], "B", false)],
            ),
            (
                "allowed to change, not said how",
                "modifies t.s, t.n\n require t.s == A\n ensure t.n' == 0",
                &[(&["A"], "?", false)],
            ),
            ("does not touch it", "require t.s == A\n ensure t.n' == 0", &[]),
            ("the only ensure cannot apply", "require t.s == A\n ensure t.s == B ==> t.s' == C", &[(&["A"], "?", false)]),
        ];
        for (what, clauses, expected) in cases {
            let expected: Vec<(Vec<String>, String, bool)> = expected
                .iter()
                .map(|(f, t, c)| (f.iter().map(|s| s.to_string()).collect(), t.to_string(), *c))
                .collect();
            assert_eq!(moves(clauses), expected, "{what}");
        }
    }

    #[test]
    fn a_machine_is_a_field_not_an_enum() {
        let prog = crate::parse(
            "@lifecycle enum S { A, B }\ntype Door { lock: S }\ntype Home { front: Door  own: S  next: Home }\n\
             intent I(h: Home, d: Door) { ensure h.front.lock' == B }",
        )
        .unwrap();
        let Declaration::Intent(i) = &prog.declarations[3].node else {
            panic!()
        };
        let found: Vec<(String, String, usize)> = lifecycle_moves(&prog, i)
            .into_iter()
            .map(|p| (p.path, format!("{}.{}", p.owner, p.field), p.moves.len()))
            .collect();
        assert_eq!(
            found,
            vec![
                ("h.front.lock".into(), "Door.lock".into(), 1),
                ("h.own".into(), "Home.own".into(), 0),
                ("d.lock".into(), "Door.lock".into(), 0),
            ]
        );
    }
}
