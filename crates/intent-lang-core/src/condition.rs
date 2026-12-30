//! The conditions of conditional clauses (`A ==> B`).
//!
//! When `A` is false the clause holds whatever the operation does, so a test
//! only checks the clause if `A` held in it. This module says what `A` is and
//! which ways it can hold; `crate::witness` solves a scenario for each way.

use std::collections::BTreeSet;

use intent_lang_syntax::ast::*;

use crate::vcgen::{expr_path, intent_frame, invariant_goal, path_to_expr};

/// A condition with more ways to hold than this keeps the disjunction that
/// would exceed it as a single branch.
const MAX_BRANCHES: usize = 16;

/// The ways the condition of `clause` can hold, one per side of every `||`
/// in it: `A || B ==> C` has the branches `A` and `B`. `None` for a clause
/// without a condition. The parts of a conjunction `(A ==> B) && (C ==> D)`
/// each contribute theirs.
///
/// Branches of an `invariant` are those of its proof obligation, which is
/// about the post-state. A post-state path the operation may not modify is
/// written as its pre-state path, since the two are equal.
pub fn condition_branches(intent: &IntentDecl, clause: &Clause) -> Option<Vec<Spanned<Expr>>> {
    let expr = match clause.kind {
        ClauseKind::Require => return None,
        ClauseKind::Ensure => clause.expr.clone(),
        ClauseKind::Invariant => invariant_goal(&clause.expr),
    };
    let branches = parts(&expr)?;
    let frame = intent_frame(intent);
    Some(
        branches
            .iter()
            .map(|b| match &frame {
                Some(f) => unprime_unmodified(b, f),
                None => b.clone(),
            })
            .collect(),
    )
}

fn parts(e: &Spanned<Expr>) -> Option<Vec<Spanned<Expr>>> {
    match &e.node {
        Expr::Paren(inner) => parts(inner),
        Expr::BinOp(l, BinOp::Implies, r) => {
            let outer = ways(l, true);
            Some(match parts(r) {
                Some(inner) => product(&outer, &inner).unwrap_or(outer),
                None => outer,
            })
        }
        Expr::BinOp(l, BinOp::And, r) => match (parts(l), parts(r)) {
            (Some(mut a), Some(b)) => {
                a.extend(b);
                Some(a)
            }
            (a, b) => a.or(b),
        },
        _ => None,
    }
}

/// Disjuncts of `e` (or of `!e` when `positive` is false).
fn ways(e: &Spanned<Expr>, positive: bool) -> Vec<Spanned<Expr>> {
    let whole = || vec![if positive { e.clone() } else { negate(e) }];
    match &e.node {
        Expr::Paren(inner) => ways(inner, positive),
        Expr::UnaryOp(UnaryOp::Not, inner) => ways(inner, !positive),
        Expr::BinOp(l, op @ (BinOp::And | BinOp::Or | BinOp::Implies), r) => {
            let left = ways(l, positive != (*op == BinOp::Implies));
            let right = ways(r, positive);
            if positive == (*op == BinOp::And) {
                product(&left, &right).unwrap_or_else(whole)
            } else if left.len() + right.len() <= MAX_BRANCHES {
                left.into_iter().chain(right).collect()
            } else {
                whole()
            }
        }
        _ => whole(),
    }
}

fn product(left: &[Spanned<Expr>], right: &[Spanned<Expr>]) -> Option<Vec<Spanned<Expr>>> {
    (left.len() * right.len() <= MAX_BRANCHES).then(|| {
        left.iter()
            .flat_map(|a| right.iter().map(move |b| and(a.clone(), b.clone())))
            .collect()
    })
}

pub(crate) fn negate(e: &Spanned<Expr>) -> Spanned<Expr> {
    Spanned::new(
        Expr::UnaryOp(
            UnaryOp::Not,
            Box::new(Spanned::new(
                Expr::Paren(Box::new(e.clone())),
                e.span.clone(),
            )),
        ),
        e.span.clone(),
    )
}

pub(crate) fn and(l: Spanned<Expr>, r: Spanned<Expr>) -> Spanned<Expr> {
    let span = l.span.clone();
    Spanned::new(Expr::BinOp(Box::new(l), BinOp::And, Box::new(r)), span)
}

/// Rebuild `e` with `f` applied to each node first; `f` returns `None` to
/// descend into the node.
pub(crate) fn rewrite(
    e: &Spanned<Expr>,
    f: &dyn Fn(&Expr) -> Option<Spanned<Expr>>,
) -> Spanned<Expr> {
    if let Some(done) = f(&e.node) {
        return done;
    }
    let rec = |x: &Spanned<Expr>| Box::new(rewrite(x, f));
    let node = match &e.node {
        Expr::IntLit(_) | Expr::BoolLit(_) | Expr::StringLit(_) | Expr::Ident(_) => e.node.clone(),
        Expr::Prime(x) => Expr::Prime(rec(x)),
        Expr::Paren(x) => Expr::Paren(rec(x)),
        Expr::FieldAccess(b, field) => Expr::FieldAccess(rec(b), field.clone()),
        Expr::Index(b, i) => Expr::Index(rec(b), rec(i)),
        Expr::BinOp(l, op, r) => Expr::BinOp(rec(l), *op, rec(r)),
        Expr::UnaryOp(op, x) => Expr::UnaryOp(*op, rec(x)),
        Expr::IfThenElse(c, t, x) => Expr::IfThenElse(rec(c), rec(t), rec(x)),
        Expr::Forall(vs, b) => Expr::Forall(vs.clone(), rec(b)),
        Expr::Exists(vs, b) => Expr::Exists(vs.clone(), rec(b)),
        Expr::Call(n, args) => Expr::Call(n.clone(), args.iter().map(|a| rewrite(a, f)).collect()),
    };
    Spanned::new(node, e.span.clone())
}

fn unprime_unmodified(e: &Spanned<Expr>, frame: &BTreeSet<String>) -> Spanned<Expr> {
    rewrite(e, &|node| match node {
        Expr::Prime(inner) => {
            let path = expr_path(&inner.node)?;
            (!frame.contains(&path)).then(|| path_to_expr(&path))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::expr_to_text;

    fn branches(modifies: &str, clause: &str) -> Option<Vec<String>> {
        let src = format!(
            "type S {{ a: Bool  b: Bool  c: Bool  d: Bool }}\n\
             intent I(s: S) {{\n modifies {modifies}\n {clause}\n}}"
        );
        let prog = intent_lang_syntax::parse(&src).unwrap();
        let intent = prog
            .declarations
            .iter()
            .find_map(|d| match &d.node {
                Declaration::Intent(i) => Some(i),
                _ => None,
            })
            .unwrap();
        condition_branches(intent, &intent.clauses[0].node)
            .map(|bs| bs.iter().map(expr_to_text).collect())
    }

    #[test]
    fn a_condition_splits_at_every_or() {
        let cases: [(&str, Option<&[&str]>); 7] = [
            ("ensure s.d' == true", None),
            ("ensure s.a ==> s.d'", Some(&["s.a"])),
            ("ensure (s.a || s.b) ==> s.d'", Some(&["s.a", "s.b"])),
            (
                "ensure (s.a && (s.b || s.c)) ==> s.d'",
                Some(&["(s.a && s.b)", "(s.a && s.c)"]),
            ),
            ("ensure !(s.a && s.b) ==> s.d'", Some(&["!(s.a)", "!(s.b)"])),
            ("ensure s.a ==> (s.b ==> s.d')", Some(&["(s.a && s.b)"])),
            (
                "ensure (s.a ==> s.d') && (s.b ==> !s.d')",
                Some(&["s.a", "s.b"]),
            ),
        ];
        for (clause, expected) in cases {
            let expected = expected.map(|e| e.iter().map(|s| s.to_string()).collect::<Vec<_>>());
            assert_eq!(branches("s.d", clause), expected, "{clause}");
        }
    }

    #[test]
    fn invariants_condition_on_the_post_state_unless_it_cannot_change() {
        assert_eq!(
            branches("s.d", "invariant s.a ==> s.d"),
            Some(vec!["s.a".to_string()])
        );
        assert_eq!(
            branches("s.a", "invariant s.a ==> s.d"),
            Some(vec!["s.a'".to_string()])
        );
    }
}
