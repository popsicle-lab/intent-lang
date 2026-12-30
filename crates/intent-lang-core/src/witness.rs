//! D8 (acceptance RFC): witness solving — concrete test inputs derived
//! from the same Z3 that checks requirement consistency.
//!
//! - happy witness: a model of require ∧ ensure ∧ invariant ∧ frame;
//! - negative witness per `require`: a model of ¬r ∧ (other requires) ∧
//!   pre-state invariants/safety (the pre-state must still be a valid
//!   world — only the violated rule distinguishes the scenario);
//! - boundary witness per closed comparison (`>=`/`<=`): the equality
//!   point, solved not guessed;
//! - condition witness per way the condition of `A ==> B` can hold: a model of
//!   the happy constraints in which that way is the only one, and no other
//!   clause's condition holds, as far as the requirements allow. A broken
//!   implementation is only visible there: where another clause asks for the
//!   same outcome, that clause's code hides the missing case.

use std::collections::{BTreeMap, BTreeSet};

use intent_lang_syntax::ast::*;
use serde::Serialize;

use crate::analysis::{clause_index, expr_to_text, Executability};
use crate::condition::{and, condition_branches, negate};
use crate::smt::{solve_constraints, SatOutcome};
use crate::vcgen::{
    frame_equalities_for, invariant_assumption, invariant_goal, mentions_post_state, SmtDecl,
    VcKind, VerificationCondition,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum WitnessKind {
    Happy,
    ViolatesRequire,
    Boundary,
    /// One way the condition of a conditional clause holds.
    Condition,
}

/// Whether some state satisfies the requirements with a branch of a
/// condition holding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    Reachable,
    /// No state that satisfies every `require` makes the branch hold.
    Unreachable,
    /// States make it hold, but the clauses ask for incompatible outcomes in
    /// all of them.
    Contradictory,
    /// Not solved, with the reason.
    Unknown(String),
}

/// One way a condition can hold.
#[derive(Debug, Clone)]
pub struct ConditionBranch {
    pub expr: Spanned<Expr>,
    pub text: String,
    /// The branches of the same condition (by index) that can be false while
    /// this one holds. A scenario exercises this branch when it holds and
    /// they do not.
    pub apart_from: Vec<usize>,
    pub reach: Reach,
}

#[derive(Debug, Clone)]
pub struct ClauseCondition {
    pub clause_id: String,
    pub branches: Vec<ConditionBranch>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ScenarioWitness {
    /// e.g. "happy", "violates TransferSafe/funds", "boundary TransferSafe/funds"
    pub label: String,
    pub kind: WitnessKind,
    /// Clause IDs this scenario exercises.
    pub clause_ids: Vec<String>,
    /// D3: whether the scenario expects rejection + unchanged state.
    pub expect_reject: bool,
    /// Pre-state / parameter assignment: dotted path → literal text.
    pub values: BTreeMap<String, String>,
    /// Post-state assignment from the model (reference only; the real
    /// oracle is the clause expression evaluated over runtime reads).
    pub expected: BTreeMap<String, String>,
}

/// All solved witnesses for one intent.
#[derive(Debug, Clone, Serialize)]
pub struct IntentWitnesses {
    pub intent: String,
    pub scenarios: Vec<ScenarioWitness>,
    /// Scenarios that could not be solved (unsat constraint combination
    /// is normal for boundaries; unknown means Z3 gave up).
    pub unsolved: Vec<String>,
    /// The condition of every machine-checkable conditional clause.
    #[serde(skip)]
    pub conditions: Vec<ClauseCondition>,
}

/// The state paths a witness reports: each parameter, or each field of a
/// struct parameter.
fn witness_paths(prog: &Program, intent: &IntentDecl) -> BTreeSet<String> {
    let mut paths = BTreeSet::new();
    for p in &intent.params {
        let ty_name = match &p.ty {
            TypeExpr::Named(n) => n.clone(),
            TypeExpr::Qualified(m, n) => format!("{m}.{n}"),
            TypeExpr::Generic(..) => {
                paths.insert(p.name.clone());
                continue;
            }
        };
        let struct_fields = prog.declarations.iter().find_map(|d| match &d.node {
            Declaration::Type(t) if t.name == ty_name => Some(&t.fields),
            _ => None,
        });
        match struct_fields {
            Some(fields) => {
                paths.extend(fields.iter().map(|f| format!("{}.{}", p.name, f.name)));
            }
            None => {
                paths.insert(p.name.clone());
            }
        }
    }
    paths
}

/// Split a model into pre-state values (`a.balance`) and post-state values
/// (`a.balance'`), keeping only the paths in `paths`.
fn split_model(
    model: Vec<(String, String)>,
    paths: &BTreeSet<String>,
) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
    let mut pre = BTreeMap::new();
    let mut post = BTreeMap::new();
    for (name, value) in model {
        match name.strip_suffix('\'') {
            Some(path) if paths.contains(path) => {
                post.insert(name, value);
            }
            None if paths.contains(&name) => {
                pre.insert(name, value);
            }
            _ => {}
        }
    }
    (pre, post)
}

/// Replace closed comparisons (`>=`, `<=`) at the equality point.
/// Returns None if the expression contains no closed comparison.
fn tighten_to_equality(e: &Spanned<Expr>) -> Option<Spanned<Expr>> {
    match &e.node {
        Expr::BinOp(l, op, r) if matches!(op, BinOp::Ge | BinOp::Le) => Some(Spanned::new(
            Expr::BinOp(l.clone(), BinOp::Eq, r.clone()),
            e.span.clone(),
        )),
        Expr::BinOp(l, op, r) => {
            // Try either side of logical connectives.
            if matches!(op, BinOp::And | BinOp::Or | BinOp::Implies) {
                if let Some(nl) = tighten_to_equality(l) {
                    return Some(Spanned::new(
                        Expr::BinOp(Box::new(nl), *op, r.clone()),
                        e.span.clone(),
                    ));
                }
                if let Some(nr) = tighten_to_equality(r) {
                    return Some(Spanned::new(
                        Expr::BinOp(l.clone(), *op, Box::new(nr)),
                        e.span.clone(),
                    ));
                }
            }
            None
        }
        Expr::Paren(inner) => tighten_to_equality(inner)
            .map(|ne| Spanned::new(Expr::Paren(Box::new(ne)), e.span.clone())),
        _ => None,
    }
}

/// At most this many violation cases per `require` (plain negation included).
const MAX_VIOLATION_CASES: usize = 8;

/// Formulas that each imply `!e`, one per way of falsifying a single atomic
/// condition while the rest of the expression's structure is held true. A
/// compound rule such as `a && b` yields `!a && b` and `a && !b`, so a reject
/// test exists for every condition, not just the one a solver happens to pick.
fn violation_cases(e: &Spanned<Expr>) -> Vec<Spanned<Expr>> {
    let mut out = match &e.node {
        Expr::Paren(inner) => violation_cases(inner),
        Expr::BinOp(l, BinOp::And, r) => {
            let mut v: Vec<_> = violation_cases(l)
                .into_iter()
                .map(|c| and(c, (**r).clone()))
                .collect();
            v.extend(
                violation_cases(r)
                    .into_iter()
                    .map(|c| and((**l).clone(), c)),
            );
            // Both sides false: needed when this conjunction sits under `||`.
            v.push(negate(e));
            v
        }
        Expr::BinOp(l, BinOp::Or, r) => {
            let (vl, vr) = (violation_cases(l), violation_cases(r));
            vl.iter()
                .flat_map(|a| vr.iter().map(move |b| and(a.clone(), b.clone())))
                .collect()
        }
        Expr::BinOp(l, BinOp::Implies, r) => violation_cases(r)
            .into_iter()
            .map(|c| and((**l).clone(), c))
            .collect(),
        // A strict comparison fails in two distinct ways: equal, or the other side larger
        // (`incoming > local` is violated by an equal and by an older version).
        Expr::BinOp(l, op @ (BinOp::Gt | BinOp::Lt), r) => {
            let flipped = if *op == BinOp::Gt {
                BinOp::Lt
            } else {
                BinOp::Gt
            };
            let mk = |o: BinOp| Spanned::new(Expr::BinOp(l.clone(), o, r.clone()), e.span.clone());
            vec![mk(BinOp::Eq), mk(flipped)]
        }
        _ => vec![negate(e)],
    };
    out.truncate(MAX_VIOLATION_CASES);
    out
}

/// Solve witnesses for every intent in the program.
/// Only machine-checkable (quantifier-free) constraint sets are attempted.
pub fn program_witnesses(prog: &Program) -> Vec<IntentWitnesses> {
    let index = clause_index(prog);
    let mut out = Vec::new();

    for d in &prog.declarations {
        let Declaration::Intent(intent) = &d.node else {
            continue;
        };

        let declarations: Vec<SmtDecl> = intent
            .params
            .iter()
            .map(|p| SmtDecl::DeclareConst(p.name.clone(), p.ty.clone()))
            .collect();
        let shell = VerificationCondition {
            name: format!("witness {}", intent.name),
            kind: VcKind::Intent,
            declarations,
            assumes: Vec::new(),
            goals: Vec::new(),
            safety_rules: Vec::new(),
            unsupported: None,
        };
        let paths = witness_paths(prog, intent);

        // Partition this intent's clauses.
        let infos: Vec<_> = index.iter().filter(|c| c.owner == intent.name).collect();
        let machine_only = |kind: &str| -> bool {
            infos
                .iter()
                .filter(|c| c.kind == kind)
                .all(|c| c.executability == Executability::Machine)
        };

        let requires: Vec<(&crate::analysis::ClauseInfo, Spanned<Expr>)> = {
            let mut v = Vec::new();
            let mut i = 0usize;
            for cl in &intent.clauses {
                let info = infos[i];
                i += 1;
                if cl.node.kind == ClauseKind::Require {
                    v.push((info, cl.node.expr.clone()));
                }
            }
            v
        };
        let ensures: Vec<Spanned<Expr>> = intent
            .clauses
            .iter()
            .filter(|c| c.node.kind == ClauseKind::Ensure)
            .map(|c| c.node.expr.clone())
            .collect();
        let invariants: Vec<Spanned<Expr>> = intent
            .clauses
            .iter()
            .filter(|c| c.node.kind == ClauseKind::Invariant)
            .map(|c| c.node.expr.clone())
            .collect();
        let ensure_ids: Vec<String> = infos
            .iter()
            .filter(|c| c.kind == "ensure")
            .map(|c| c.id.clone())
            .collect();

        let frame = frame_equalities_for(prog, intent);

        let mut scenarios = Vec::new();
        let mut unsolved = Vec::new();
        let mut conditions: Vec<ClauseCondition> = intent
            .clauses
            .iter()
            .zip(&infos)
            .filter(|(_, info)| info.executability == Executability::Machine)
            .filter_map(|(cl, info)| {
                let branches = condition_branches(intent, &cl.node)?
                    .into_iter()
                    .map(|expr| ConditionBranch {
                        text: expr_to_text(&expr),
                        expr,
                        apart_from: Vec::new(),
                        reach: Reach::Unknown(
                            "no scenario is solved for an intent with quantified clauses"
                                .to_string(),
                        ),
                    })
                    .collect();
                Some(ClauseCondition {
                    clause_id: info.id.clone(),
                    branches,
                })
            })
            .collect();

        // If any require/ensure is quantified, skip witness generation for
        // this intent entirely (manual item per D7).
        if !(machine_only("require") && machine_only("ensure") && machine_only("invariant")) {
            out.push(IntentWitnesses {
                intent: intent.name.clone(),
                scenarios,
                unsolved: vec!["quantified clauses — manual acceptance item (D7)".to_string()],
                conditions,
            });
            continue;
        }

        // ── Happy witness ─────────────────────────────────
        {
            let mut cs: Vec<Spanned<Expr>> = Vec::new();
            cs.extend(requires.iter().map(|(_, e)| e.clone()));
            cs.extend(ensures.iter().cloned());
            for inv in &invariants {
                cs.extend(invariant_assumption(inv));
                cs.push(invariant_goal(inv));
            }
            cs.extend(frame.iter().cloned());
            match solve_constraints(&shell, prog, &cs) {
                SatOutcome::Sat { model } => {
                    let (values, expected) = split_model(model, &paths);
                    scenarios.push(ScenarioWitness {
                        label: "happy".to_string(),
                        kind: WitnessKind::Happy,
                        clause_ids: ensure_ids.clone(),
                        expect_reject: false,
                        values,
                        expected,
                    });
                }
                SatOutcome::Unsat => unsolved.push(
                    "happy: clauses unsatisfiable (should have been caught by V0020)".to_string(),
                ),
                SatOutcome::Unknown { reason } => unsolved.push(format!("happy: {reason}")),
                SatOutcome::Error { message } => unsolved.push(format!("happy: {message}")),
            }
        }

        // ── Negative witnesses: violate each require ──────
        // The plain negation first, then one case per atomic condition, so
        // compound rules get a reject test for every way they can fail.
        for (info, req) in &requires {
            let mut base: Vec<Spanned<Expr>> = Vec::new();
            for (other_info, other) in &requires {
                if other_info.id != info.id {
                    base.push(other.clone());
                }
            }
            // The pre-state must still be a valid world.
            base.extend(invariants.iter().filter_map(invariant_assumption));
            let mut cases = vec![negate(req)];
            cases.extend(violation_cases(req));
            cases.truncate(MAX_VIOLATION_CASES + 1);
            let mut seen: Vec<BTreeMap<String, String>> = Vec::new();
            for (k, case) in cases.iter().enumerate() {
                let mut cs = base.clone();
                cs.push(case.clone());
                match solve_constraints(&shell, prog, &cs) {
                    SatOutcome::Sat { model } => {
                        let (values, _) = split_model(model, &paths);
                        if seen.contains(&values) {
                            continue;
                        }
                        seen.push(values.clone());
                        let label = if seen.len() == 1 {
                            format!("violates {}", info.id)
                        } else {
                            format!("violates {} case {}", info.id, seen.len())
                        };
                        scenarios.push(ScenarioWitness {
                            label,
                            kind: WitnessKind::ViolatesRequire,
                            clause_ids: vec![info.id.clone()],
                            expect_reject: info.else_reject,
                            values,
                            expected: BTreeMap::new(),
                        });
                    }
                    // A single-condition case can be impossible under the
                    // other requires (e.g. an enum with no third variant);
                    // only the plain negation being unsat is worth reporting.
                    SatOutcome::Unsat if k == 0 => {
                        unsolved.push(format!(
                            "violates {}: unreachable (implied by other requires)",
                            info.id
                        ));
                        break;
                    }
                    SatOutcome::Unsat => {}
                    SatOutcome::Unknown { reason } => {
                        unsolved.push(format!("violates {}: {reason}", info.id))
                    }
                    SatOutcome::Error { message } => {
                        unsolved.push(format!("violates {}: {message}", info.id))
                    }
                }
            }
        }

        // ── Boundary witnesses: closed comparisons at equality ──
        for (info, req) in &requires {
            let Some(tightened) = tighten_to_equality(req) else {
                continue;
            };
            let mut cs: Vec<Spanned<Expr>> = Vec::new();
            cs.push(tightened);
            for (other_info, other) in &requires {
                if other_info.id != info.id {
                    cs.push(other.clone());
                }
            }
            cs.extend(ensures.iter().cloned());
            for inv in &invariants {
                cs.extend(invariant_assumption(inv));
                cs.push(invariant_goal(inv));
            }
            cs.extend(frame.iter().cloned());
            match solve_constraints(&shell, prog, &cs) {
                SatOutcome::Sat { model } => {
                    let (values, expected) = split_model(model, &paths);
                    scenarios.push(ScenarioWitness {
                        label: format!("boundary {}", info.id),
                        kind: WitnessKind::Boundary,
                        clause_ids: ensure_ids.clone(),
                        expect_reject: false,
                        values,
                        expected,
                    });
                }
                // Unsat boundary is normal (equality point excluded by
                // other constraints) — not an error, just skip.
                SatOutcome::Unsat => {}
                SatOutcome::Unknown { reason } => {
                    unsolved.push(format!("boundary {}: {reason}", info.id))
                }
                SatOutcome::Error { message } => {
                    unsolved.push(format!("boundary {}: {message}", info.id))
                }
            }
        }

        // ── Condition witnesses: every way a condition can hold ──
        let mut pre_world: Vec<Spanned<Expr>> = requires.iter().map(|(_, e)| e.clone()).collect();
        pre_world.extend(invariants.iter().filter_map(invariant_assumption));
        let mut satisfied = pre_world.clone();
        satisfied.extend(ensures.iter().cloned());
        satisfied.extend(invariants.iter().map(invariant_goal));
        satisfied.extend(frame.iter().cloned());
        let query = ConditionQuery {
            solve: &|cs| solve_constraints(&shell, prog, cs),
            pre_world: &pre_world,
            satisfied: &satisfied,
        };
        for (c, b, model) in solve_conditions(&query, &mut conditions) {
            let (values, expected) = split_model(model, &paths);
            if scenarios
                .iter()
                .any(|s| s.kind != WitnessKind::ViolatesRequire && s.values == values)
            {
                continue;
            }
            let id = &conditions[c].clause_id;
            scenarios.push(ScenarioWitness {
                label: if b == 0 {
                    format!("exercises {id}")
                } else {
                    format!("exercises {id} case {}", b + 1)
                },
                kind: WitnessKind::Condition,
                clause_ids: vec![id.clone()],
                expect_reject: false,
                values,
                expected,
            });
        }

        out.push(IntentWitnesses {
            intent: intent.name.clone(),
            scenarios,
            unsolved,
            conditions,
        });
    }

    out
}

/// (condition, branch, model of a state in which it holds).
type BranchModel = (usize, usize, Vec<(String, String)>);

struct ConditionQuery<'a> {
    solve: &'a dyn Fn(&[Spanned<Expr>]) -> SatOutcome,
    /// Every `require` and pre-state invariant.
    pre_world: &'a [Spanned<Expr>],
    /// `pre_world` and everything the operation must achieve.
    satisfied: &'a [Spanned<Expr>],
}

/// Solve every branch whose truth the initial state decides, filling in
/// `apart_from` and `reach`. Returns a model per reachable branch.
fn solve_conditions(q: &ConditionQuery, conditions: &mut [ClauseCondition]) -> Vec<BranchModel> {
    let snapshot: Vec<Vec<Spanned<Expr>>> = conditions
        .iter()
        .map(|c| c.branches.iter().map(|b| b.expr.clone()).collect())
        .collect();
    let mut models = Vec::new();
    for (c, condition) in conditions.iter_mut().enumerate() {
        for (b, branch) in condition.branches.iter_mut().enumerate() {
            if mentions_post_state(&branch.expr) {
                branch.reach = Reach::Unknown(
                    "depends on the state after the operation, which the initial state does not decide"
                        .to_string(),
                );
                continue;
            }
            // Branches to keep false: this clause's others, then every other
            // clause's.
            let own = (0..snapshot[c].len()).filter(|o| *o != b).map(|o| (c, o));
            let foreign = (0..snapshot.len())
                .filter(|o| *o != c)
                .flat_map(|o| (0..snapshot[o].len()).map(move |i| (o, i)));
            let others: Vec<(usize, usize)> = own
                .chain(foreign)
                .filter(|(o, i)| !mentions_post_state(&snapshot[*o][*i]))
                .collect();
            let mut held = q.satisfied.to_vec();
            held.push(branch.expr.clone());
            let without = |apart: &[(usize, usize)]| {
                let mut cs = held.clone();
                cs.extend(apart.iter().map(|(o, i)| negate(&snapshot[*o][*i])));
                (q.solve)(&cs)
            };
            let (apart, model) = match without(&others) {
                SatOutcome::Sat { model } => (others, model),
                _ => {
                    let mut model = match without(&[]) {
                        SatOutcome::Sat { model } => model,
                        SatOutcome::Unsat => {
                            let mut world = q.pre_world.to_vec();
                            world.push(branch.expr.clone());
                            branch.reach = match (q.solve)(&world) {
                                SatOutcome::Sat { .. } => Reach::Contradictory,
                                SatOutcome::Unsat => Reach::Unreachable,
                                SatOutcome::Unknown { reason: m }
                                | SatOutcome::Error { message: m } => Reach::Unknown(m),
                            };
                            continue;
                        }
                        SatOutcome::Unknown { reason: m } | SatOutcome::Error { message: m } => {
                            branch.reach = Reach::Unknown(m);
                            continue;
                        }
                    };
                    let mut apart = Vec::new();
                    for o in others {
                        apart.push(o);
                        match without(&apart) {
                            SatOutcome::Sat { model: m } => model = m,
                            _ => {
                                apart.pop();
                            }
                        }
                    }
                    (apart, model)
                }
            };
            branch.reach = Reach::Reachable;
            branch.apart_from = apart
                .iter()
                .filter(|(o, _)| *o == c)
                .map(|(_, i)| *i)
                .collect();
            models.push((c, b, model));
        }
    }
    models
}
