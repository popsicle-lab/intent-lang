//! D5 (rfc-modeling-integrity): `example` block checking.
//!
//! An example pins the author's *intent* with concrete values. Z3 checks
//! that the values are consistent with every clause — the only machine
//! check that can catch formalization drift ("the formula is self-
//! consistent but not what the author meant").

use intent_lang_syntax::ast::*;
use serde::Serialize;

use crate::analysis::{clause_index, expr_to_text, ClauseInfo};
use crate::smt::{solve_constraints, SatOutcome};
use crate::vcgen::{
    frame_equalities_for, invariant_assumption, invariant_goal, safety_applies_to, SmtDecl, VcKind,
    VerificationCondition,
};

#[derive(Debug, Clone, Serialize)]
pub struct ExampleResult {
    pub intent: String,
    pub title: Option<String>,
    pub status: ExampleStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ExampleStatus {
    /// The example satisfies every clause of its intent.
    Consistent,
    /// The example contradicts a specific clause — formalization drift.
    Violates { clause_id: String, clause: String },
    /// The example changes a field outside the intent's frame
    /// (`modifies`, or the fields its ensures prime). Attributed to
    /// `<Intent>/frame`, the ID acceptance reports use for frame checks.
    ViolatesFrame { clause_id: String, field: String },
    /// Individually fine, but the example + full clause set is unsat.
    Inconsistent,
    /// Z3 could not decide.
    Unknown { reason: String },
}

/// Turn an example binding into an equality constraint `path == value`.
fn binding_eq(b: &ExampleBinding) -> Spanned<Expr> {
    let span = b.path.span.merge(&b.value.span);
    Spanned::new(
        Expr::BinOp(
            Box::new(b.path.clone()),
            BinOp::Eq,
            Box::new(b.value.clone()),
        ),
        span,
    )
}

/// Check every `example` declaration in the program.
pub fn check_examples(prog: &Program) -> Vec<ExampleResult> {
    let index = clause_index(prog);
    let mut results = Vec::new();

    for d in &prog.declarations {
        let Declaration::Example(ex) = &d.node else {
            continue;
        };
        let Some(intent) = prog.declarations.iter().find_map(|d| match &d.node {
            Declaration::Intent(i) if i.name == ex.intent => Some(i),
            _ => None,
        }) else {
            // Unknown intent is already an E0008 typecheck error; skip here.
            continue;
        };

        results.push(check_one(prog, &index, ex, intent));
    }

    results
}

fn check_one(
    prog: &Program,
    index: &[ClauseInfo],
    ex: &ExampleDecl,
    intent: &IntentDecl,
) -> ExampleResult {
    // Base constraints: given + expect equalities + frame equalities (D2 —
    // post-state fields the example doesn't mention follow frame semantics).
    let bindings: Vec<Spanned<Expr>> = ex
        .given
        .iter()
        .chain(ex.expect.iter())
        .map(binding_eq)
        .collect();
    let frame = frame_equalities_for(prog, intent);
    let mut base = bindings.clone();
    base.extend(frame.iter().cloned());

    let declarations: Vec<SmtDecl> = intent
        .params
        .iter()
        .map(|p| SmtDecl::DeclareConst(p.name.clone(), p.ty.clone()))
        .collect();
    let vc_shell = VerificationCondition {
        name: format!("example {}", ex.intent),
        kind: VcKind::Intent,
        declarations,
        assumes: Vec::new(),
        goals: Vec::new(),
        safety_rules: Vec::new(),
        unsupported: None,
    };

    let result = |status| ExampleResult {
        intent: ex.intent.clone(),
        title: ex.title.clone(),
        status,
    };
    let undecided = |o: SatOutcome| match o {
        SatOutcome::Unknown { reason } => Some(ExampleStatus::Unknown { reason }),
        SatOutcome::Error { message } => Some(ExampleStatus::Unknown { reason: message }),
        _ => None,
    };

    // The bindings and the frame are checked before any clause: when they
    // already contradict each other, the first clause checked would take
    // the blame for a field the example was never allowed to change.
    match solve_constraints(&vc_shell, prog, &bindings) {
        SatOutcome::Unsat => return result(ExampleStatus::Inconsistent),
        o @ (SatOutcome::Unknown { .. } | SatOutcome::Error { .. }) => {
            return result(undecided(o).unwrap())
        }
        SatOutcome::Sat { .. } => {}
    }
    match solve_constraints(&vc_shell, prog, &base) {
        SatOutcome::Sat { .. } => {}
        SatOutcome::Unsat => {
            let field = frame
                .iter()
                .find(|eq| {
                    let mut one = bindings.clone();
                    one.push((*eq).clone());
                    matches!(solve_constraints(&vc_shell, prog, &one), SatOutcome::Unsat)
                })
                .map(|eq| match &eq.node {
                    Expr::BinOp(l, BinOp::Eq, _) => {
                        expr_to_text(l).trim_end_matches('\'').to_string()
                    }
                    _ => expr_to_text(eq),
                })
                .unwrap_or_else(|| "(several fields together)".to_string());
            return result(ExampleStatus::ViolatesFrame {
                clause_id: format!("{}/frame", intent.name),
                field,
            });
        }
        o => return result(undecided(o).unwrap()),
    }

    // Per-clause check: pinpoint which clause the example contradicts. The
    // safety rules governing the intent are invariants of it, and an
    // invariant is checked the way it is proved: of the post-state, and of
    // the pre-state when it has a pre-state form.
    let intent_clauses = intent
        .clauses
        .iter()
        .zip(index.iter().filter(|c| c.owner == intent.name))
        .map(|(cl, info)| (info, &cl.node.expr, cl.node.kind == ClauseKind::Invariant));
    let safety_clauses = prog
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Safety(s) if safety_applies_to(&s.params, intent) => Some(s),
            _ => None,
        })
        .flat_map(|s| {
            s.invariants
                .iter()
                .zip(index.iter().filter(move |c| c.owner == s.name))
                .map(|(expr, info)| (info, expr, true))
        });
    let mut clause_exprs: Vec<(String, String, Spanned<Expr>)> = Vec::new();
    for (info, expr, invariant) in intent_clauses.chain(safety_clauses) {
        if invariant {
            clause_exprs.push((info.id.clone(), info.text.clone(), invariant_goal(expr)));
            if let Some(pre) = invariant_assumption(expr) {
                clause_exprs.push((format!("{} (pre-state)", info.id), info.text.clone(), pre));
            }
        } else {
            clause_exprs.push((info.id.clone(), info.text.clone(), expr.clone()));
        }
    }

    for (id, text, expr) in &clause_exprs {
        let mut constraints = base.clone();
        constraints.push(expr.clone());
        match solve_constraints(&vc_shell, prog, &constraints) {
            SatOutcome::Sat { .. } => {}
            SatOutcome::Unsat => {
                return ExampleResult {
                    intent: ex.intent.clone(),
                    title: ex.title.clone(),
                    status: ExampleStatus::Violates {
                        clause_id: id.clone(),
                        clause: text.clone(),
                    },
                };
            }
            SatOutcome::Unknown { reason } => {
                return ExampleResult {
                    intent: ex.intent.clone(),
                    title: ex.title.clone(),
                    status: ExampleStatus::Unknown { reason },
                };
            }
            // A query that lost assertions can only come back weaker, so the
            // risk here is a `Violates` we failed to see — never report the
            // example as consistent on that basis.
            SatOutcome::Error { message } => {
                return ExampleResult {
                    intent: ex.intent.clone(),
                    title: ex.title.clone(),
                    status: ExampleStatus::Unknown { reason: message },
                };
            }
        }
    }

    // Combined check: bindings + all clauses at once.
    let mut constraints = base.clone();
    for (_, _, expr) in &clause_exprs {
        constraints.push(expr.clone());
    }
    match solve_constraints(&vc_shell, prog, &constraints) {
        SatOutcome::Sat { .. } => ExampleResult {
            intent: ex.intent.clone(),
            title: ex.title.clone(),
            status: ExampleStatus::Consistent,
        },
        SatOutcome::Unsat => ExampleResult {
            intent: ex.intent.clone(),
            title: ex.title.clone(),
            status: ExampleStatus::Inconsistent,
        },
        SatOutcome::Unknown { reason } => ExampleResult {
            intent: ex.intent.clone(),
            title: ex.title.clone(),
            status: ExampleStatus::Unknown { reason },
        },
        SatOutcome::Error { message } => ExampleResult {
            intent: ex.intent.clone(),
            title: ex.title.clone(),
            status: ExampleStatus::Unknown { reason: message },
        },
    }
}

/// Text of an example's given bindings — used in reports.
pub fn example_summary(ex: &ExampleDecl) -> String {
    let given: Vec<String> = ex
        .given
        .iter()
        .map(|b| format!("{}={}", expr_to_text(&b.path), expr_to_text(&b.value)))
        .collect();
    given.join(", ")
}
