//! Bounded exploration (rfc-bounded-exploration): run the operations of the
//! requirements in every order a configuration allows, over channels that may
//! reorder, repeat, lose or hold back messages, and look for the shortest
//! sequence that breaks a safety rule.
//!
//! The answer is about the configured model and its bounds, never "safe".

pub mod config;
mod eval;
mod model;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use intent_lang_syntax::ast::Program;
use serde::{Deserialize, Serialize};

use crate::smt::StateValue;
use config::Config;
use eval::{settle, Env, Value};
use model::{join, Fill, Instance, Model, Operation, Role};
pub use model::{Scope, Unsupported};

// ── Report ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize)]
pub struct Exploration {
    pub verdict: Verdict,
    /// Why the model could not be explored.
    pub reason: Option<String>,
    /// Every state the bounds allow was visited.
    pub complete: bool,
    /// The bounds that kept something from happening.
    pub limits_hit: Vec<String>,
    /// Faults the configuration does not allow at all, so nothing here says
    /// what they would do.
    pub faults_off: Vec<String>,
    /// Clauses left out with `--without`.
    pub without: Vec<String>,
    /// Intents of the file that take no part.
    pub not_modeled: Vec<String>,
    /// Object → type.
    pub objects: BTreeMap<String, String>,
    pub properties: Vec<PropertyResult>,
    /// The shortest one per rule.
    pub counterexamples: Vec<Counterexample>,
    pub stats: Stats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Violated,
    /// Within the bounds; says nothing about what lies outside.
    NoneFound,
    ResourceExhausted,
    Unsupported,
}

#[derive(Debug, Clone, Serialize)]
pub struct PropertyResult {
    pub rule: String,
    pub text: String,
    pub scope: Scope,
    pub violated: bool,
    /// States (or steps) it was evaluated on. Zero: nothing was checked.
    pub checked: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Counterexample {
    pub kind: FindingKind,
    /// The safety or intent clause, or for the other kinds the operation.
    pub rule: String,
    pub text: String,
    /// Which object each parameter of the rule is.
    pub objects: BTreeMap<String, String>,
    pub initial: Vec<Assigned>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FindingKind {
    /// A safety rule or an invariant of an operation does not hold.
    Property,
    /// A message arrived, or a reconnect required an operation, where its
    /// `require` does not hold and nothing says what happens then.
    Unspecified,
    /// The `require`s hold and no outcome satisfies the `ensure`s.
    NoOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assigned {
    pub path: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Step {
    /// 1-based.
    pub n: usize,
    pub kind: StepKind,
    #[serde(default)]
    pub operation: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
    /// Operation parameter → object, or the message's label.
    #[serde(default)]
    pub objects: BTreeMap<String, String>,
    /// Values of the parameters that are no objects.
    #[serde(default)]
    pub inputs: Vec<Assigned>,
    /// The message delivered or lost.
    #[serde(default)]
    pub message: Option<Message>,
    #[serde(default)]
    pub sent: Option<Message>,
    /// It is delivered and stays in the channel to arrive again.
    #[serde(default)]
    pub repeats: bool,
    /// The `else reject` clauses that did not hold: nothing changes.
    #[serde(default)]
    pub rejected_by: Vec<String>,
    pub changes: Vec<StateValue>,
    /// Labels of the messages under way after the step.
    pub pending: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `control#2`: the second message sent to `control`.
    pub label: String,
    pub fields: Vec<Assigned>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepKind {
    Action,
    Deliver,
    Drop,
    Disconnect,
    Reconnect,
    /// An operation due after a reconnect.
    Resync,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Stats {
    pub states: usize,
    pub transitions: usize,
    pub depth: usize,
    /// States in which nothing was under way or due.
    pub quiescent_states: usize,
    pub operations: BTreeMap<String, OperationStats>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OperationStats {
    pub applied: usize,
    pub rejected: usize,
}

// ── Search ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct State {
    values: Vec<Value>,
    queues: Vec<Vec<Vec<Value>>>,
    up: Vec<bool>,
    /// Instances due after a reconnect.
    due: BTreeSet<usize>,
    /// Uses of each action, then duplicates, drops and disconnects of each
    /// channel.
    used: Vec<usize>,
}

/// A step as the search keeps it; [`Search::trace`] turns it into a [`Step`].
#[derive(Debug, Clone)]
struct Move {
    kind: StepKind,
    instance: Option<usize>,
    channel: Option<usize>,
    inputs: Vec<(usize, Value)>,
    message: Option<Vec<Value>>,
    sent: Option<Vec<Value>>,
    repeats: bool,
    rejected_by: Vec<String>,
}

struct Node {
    state: State,
    from: Option<(usize, Move)>,
    depth: usize,
}

enum Ran {
    /// A caller contract does not hold.
    Unspecified(String),
    Rejected(Vec<String>),
    /// Values of every slot after the operation, one per allowed outcome.
    Outcomes(Vec<Vec<Value>>),
}

struct Search<'m> {
    m: &'m Model,
    nodes: Vec<Node>,
    seen: HashMap<State, usize>,
    limits: BTreeSet<String>,
    stats: Stats,
    checked: Vec<usize>,
    found: BTreeMap<(FindingKind, String), Counterexample>,
}

/// Explore `prog` as `config` says, leaving out the clauses `without`.
pub fn explore(prog: &Program, config: &Config, without: &[String]) -> Exploration {
    let mut out = Exploration {
        verdict: Verdict::Unsupported,
        reason: None,
        complete: false,
        limits_hit: Vec::new(),
        faults_off: Vec::new(),
        without: without.to_vec(),
        not_modeled: Vec::new(),
        objects: config
            .objects
            .iter()
            .map(|(name, o)| (name.clone(), o.ty.clone()))
            .collect(),
        properties: Vec::new(),
        counterexamples: Vec::new(),
        stats: Stats::default(),
    };
    let model = match Model::new(prog, config, without) {
        Ok(m) => m,
        Err(reason) => {
            out.reason = Some(reason);
            return out;
        }
    };
    out.not_modeled = model.not_modeled.clone();
    for c in &model.channels {
        for (fault, off) in [
            ("reorder", !c.reorder),
            ("duplicates", c.duplicates == 0),
            ("drops", c.drops == 0),
            ("disconnects", c.disconnects == 0),
        ] {
            if off {
                out.faults_off.push(format!("channels.{}.{fault}", c.name));
            }
        }
    }
    let mut search = Search {
        m: &model,
        nodes: Vec::new(),
        seen: HashMap::new(),
        limits: BTreeSet::new(),
        stats: Stats::default(),
        checked: vec![0; model.properties.len()],
        found: BTreeMap::new(),
    };
    for o in &model.operations {
        search.stats.operations.entry(o.name.clone()).or_default();
    }
    let ended = search.run(config.model.max_depth, config.model.max_states);
    out.limits_hit = search.limits.iter().cloned().collect();
    out.properties = model
        .properties
        .iter()
        .zip(&search.checked)
        .map(|(p, checked)| PropertyResult {
            rule: p.id.clone(),
            text: p.text.clone(),
            scope: p.scope,
            violated: search
                .found
                .contains_key(&(FindingKind::Property, p.id.clone())),
            checked: *checked,
        })
        .collect();
    out.counterexamples = search.found.into_values().collect();
    out.counterexamples.sort_by_key(|c| c.steps.len());
    out.stats = search.stats;
    match ended {
        Err(reason) => out.reason = Some(reason),
        Ok(exhausted) => {
            out.complete = !exhausted && !out.limits_hit.iter().any(|l| l == "max_depth");
            out.verdict = if !out.counterexamples.is_empty() {
                Verdict::Violated
            } else if exhausted {
                Verdict::ResourceExhausted
            } else {
                Verdict::NoneFound
            };
        }
    }
    out
}

/// Does safety rule `rule` hold on observed values? `binding` says which
/// object each of its parameters is; `before` and `after` map
/// `object.field` to values written as reports write them.
pub fn judge(
    prog: &Program,
    objects: &BTreeMap<String, String>,
    rule: &str,
    binding: &BTreeMap<String, String>,
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Result<bool, Unsupported> {
    model::Rule::new(prog, objects, rule, binding)?.holds(before, after)
}

impl Search<'_> {
    /// Breadth first, so the first violation found is a shortest one.
    /// `Ok(true)` when the number of states ran out.
    fn run(&mut self, max_depth: usize, max_states: usize) -> Result<bool, Unsupported> {
        let m = self.m;
        let initial = State {
            values: m.initial.clone(),
            queues: vec![Vec::new(); m.channels.len()],
            up: vec![true; m.channels.len()],
            due: BTreeSet::new(),
            used: vec![0; m.action_limits.len() + 3 * m.channels.len()],
        };
        self.seen.insert(initial.clone(), 0);
        self.nodes.push(Node {
            state: initial,
            from: None,
            depth: 0,
        });
        self.check_state(0)?;
        let mut next = 0;
        while next < self.nodes.len() {
            let depth = self.nodes[next].depth;
            let moves = self.moves(next)?;
            if depth == max_depth {
                if moves.iter().any(|(_, s)| !self.seen.contains_key(s)) {
                    self.limits.insert("max_depth".to_string());
                }
                next += 1;
                continue;
            }
            for (step, state) in moves {
                self.stats.transitions += 1;
                self.check_step(next, &step, &state)?;
                if self.seen.contains_key(&state) {
                    continue;
                }
                if self.nodes.len() >= max_states {
                    self.limits.insert("max_states".to_string());
                    self.stats.states = self.nodes.len();
                    return Ok(true);
                }
                self.seen.insert(state.clone(), self.nodes.len());
                self.nodes.push(Node {
                    state,
                    from: Some((next, step)),
                    depth: depth + 1,
                });
                self.stats.depth = depth + 1;
                self.check_state(self.nodes.len() - 1)?;
            }
            next += 1;
        }
        self.stats.states = self.nodes.len();
        Ok(false)
    }

    fn check_state(&mut self, node: usize) -> Result<(), Unsupported> {
        let m = self.m;
        let s = &self.nodes[node].state;
        let quiet =
            s.queues.iter().all(Vec::is_empty) && s.up.iter().all(|u| *u) && s.due.is_empty();
        self.stats.quiescent_states += usize::from(quiet);
        for (k, p) in m.properties.iter().enumerate() {
            if p.relation || (p.scope == Scope::Quiescent && !quiet) {
                continue;
            }
            self.checked[k] += 1;
            for (objects, code) in &p.instances {
                let values = &self.nodes[node].state.values;
                let env = Env {
                    pre: values,
                    post: &[],
                };
                if !code.holds(&env)? {
                    self.report(FindingKind::Property, &p.id, &p.text, objects, node, None);
                }
            }
        }
        Ok(())
    }

    fn check_step(&mut self, from: usize, step: &Move, to: &State) -> Result<(), Unsupported> {
        let m = self.m;
        for (k, p) in m.properties.iter().enumerate().filter(|(_, p)| p.relation) {
            self.checked[k] += 1;
            for (objects, code) in &p.instances {
                let post: Vec<Option<Value>> = to.values.iter().cloned().map(Some).collect();
                let env = Env {
                    pre: &self.nodes[from].state.values,
                    post: &post,
                };
                if !code.holds(&env)? {
                    let last = Some((step.clone(), to.clone()));
                    self.report(FindingKind::Property, &p.id, &p.text, objects, from, last);
                }
            }
        }
        Ok(())
    }

    fn report(
        &mut self,
        kind: FindingKind,
        rule: &str,
        text: &str,
        objects: &BTreeMap<String, String>,
        node: usize,
        last: Option<(Move, State)>,
    ) {
        let key = (kind, rule.to_string());
        if self.found.contains_key(&key) {
            return;
        }
        let (initial, steps) = self.trace(node, last);
        self.found.insert(
            key,
            Counterexample {
                kind,
                rule: rule.to_string(),
                text: text.to_string(),
                objects: objects.clone(),
                initial,
                steps,
            },
        );
    }

    /// Whether counter `k` may still go up to `max`.
    fn allows(&mut self, s: &State, k: usize, max: Option<usize>, limit: &str) -> bool {
        let ok = max.is_none_or(|max| s.used[k] < max);
        // A fault with a maximum of zero is switched off, not cut short.
        if !ok && max != Some(0) {
            self.limits.insert(limit.to_string());
        }
        ok
    }

    fn moves(&mut self, node: usize) -> Result<Vec<(Move, State)>, Unsupported> {
        let m = self.m;
        let s = self.nodes[node].state.clone();
        let mut out = Vec::new();
        for (k, i) in m.instances.iter().enumerate() {
            match i.role {
                Role::Action(a) => {
                    let (name, max) = &m.action_limits[a];
                    if !self.allows(&s, a, *max, &format!("actions.{name}.max")) {
                        continue;
                    }
                    let mut start = s.clone();
                    // Without a maximum the count says nothing about the state.
                    start.used[a] += usize::from(max.is_some());
                    self.operate(node, k, StepKind::Action, None, start, &mut out)?;
                }
                Role::Reconnect(c) if s.due.contains(&k) && s.up[c] => {
                    let mut start = s.clone();
                    start.due.remove(&k);
                    self.operate(node, k, StepKind::Resync, None, start, &mut out)?;
                }
                Role::Reconnect(_) => {}
                Role::Deliver(c) => {
                    if !s.up[c] {
                        continue;
                    }
                    for at in self.deliverable(&s, c) {
                        let message = s.queues[c][at].clone();
                        let mut start = s.clone();
                        start.queues[c].remove(at);
                        let once = Some((message.clone(), false));
                        self.operate(node, k, StepKind::Deliver, once, start, &mut out)?;
                        let (counter, max) = (self.counter(c, 0), m.channels[c].duplicates);
                        let limit = format!("channels.{}.duplicates", m.channels[c].name);
                        if self.allows(&s, counter, Some(max), &limit) {
                            let mut start = s.clone();
                            start.used[counter] += 1;
                            let again = Some((message, true));
                            self.operate(node, k, StepKind::Deliver, again, start, &mut out)?;
                        }
                    }
                }
            }
        }
        for (c, channel) in m.channels.iter().enumerate() {
            let env = |kind| Move {
                kind,
                instance: None,
                channel: Some(c),
                inputs: Vec::new(),
                message: None,
                sent: None,
                repeats: false,
                rejected_by: Vec::new(),
            };
            let limit = |what: &str| format!("channels.{}.{what}", channel.name);
            let drops = self.counter(c, 1);
            for at in self.deliverable(&s, c) {
                if !self.allows(&s, drops, Some(channel.drops), &limit("drops")) {
                    break;
                }
                let mut next = s.clone();
                let message = next.queues[c].remove(at);
                next.used[drops] += 1;
                let step = Move {
                    message: Some(message),
                    ..env(StepKind::Drop)
                };
                out.push((step, next));
            }
            let breaks = self.counter(c, 2);
            if !s.up[c] {
                let mut next = s.clone();
                next.up[c] = true;
                let due = m.instances.iter().enumerate();
                next.due.extend(
                    due.filter(|(_, i)| i.role == Role::Reconnect(c))
                        .map(|(k, _)| k),
                );
                out.push((env(StepKind::Reconnect), next));
            } else if self.allows(&s, breaks, Some(channel.disconnects), &limit("disconnects")) {
                let mut next = s.clone();
                next.up[c] = false;
                next.used[breaks] += 1;
                if channel.lose {
                    next.queues[c].clear();
                }
                out.push((env(StepKind::Disconnect), next));
            }
        }
        Ok(out)
    }

    fn counter(&self, channel: usize, which: usize) -> usize {
        self.m.action_limits.len() + 3 * channel + which
    }

    /// Positions of the messages that can arrive next. Equal messages are one.
    fn deliverable(&self, s: &State, c: usize) -> Vec<usize> {
        let q = &s.queues[c];
        if !self.m.channels[c].reorder {
            return (0..q.len().min(1)).collect();
        }
        (0..q.len()).filter(|i| !q[..*i].contains(&q[*i])).collect()
    }

    /// Run instance `k` from `start` (counters and queue already updated),
    /// adding a move per outcome.
    fn operate(
        &mut self,
        node: usize,
        k: usize,
        kind: StepKind,
        incoming: Option<(Vec<Value>, bool)>,
        start: State,
        out: &mut Vec<(Move, State)>,
    ) -> Result<(), Unsupported> {
        let m = self.m;
        let i = &m.instances[k];
        let op = &m.operations[i.operation];
        for inputs in &i.inputs {
            let mut pre: Vec<Value> = vec![Value::Bool(false); op.leaves.len()];
            for (slot, v) in inputs {
                pre[*slot] = v.clone();
            }
            for (p, fill) in op.params.iter().zip(&i.fills) {
                let values = match (fill, &incoming) {
                    (Fill::Object(o), _) => &start.values[m.objects[*o].base..],
                    (Fill::Incoming, Some((message, _))) => message,
                    _ => continue,
                };
                pre[p.base..p.base + p.leaves.len()].clone_from_slice(&values[..p.leaves.len()]);
            }
            if let Some(route) = &i.route {
                let env = Env {
                    pre: &pre,
                    post: &[],
                };
                if !route.holds(&env)? {
                    continue;
                }
            }
            let step = Move {
                kind,
                instance: Some(k),
                channel: match i.role {
                    Role::Deliver(c) | Role::Reconnect(c) => Some(c),
                    Role::Action(_) => None,
                },
                inputs: inputs.clone(),
                message: incoming.as_ref().map(|(m, _)| m.clone()),
                sent: None,
                repeats: incoming.as_ref().is_some_and(|(_, again)| *again),
                rejected_by: Vec::new(),
            };
            let ran = self.execute(op, &pre)?;
            let count = self.stats.operations.entry(op.name.clone()).or_default();
            match ran {
                Ran::Unspecified(clause) => {
                    // Nobody is obliged to start an action, but a message
                    // arrives whether the receiver is ready or not.
                    if kind != StepKind::Action {
                        let text = format!("`{clause}` does not hold when `{}` is due", op.name);
                        let last = Some((step, start.clone()));
                        let none = BTreeMap::new();
                        self.report(FindingKind::Unspecified, &clause, &text, &none, node, last);
                    }
                }
                Ran::Rejected(by) => {
                    count.rejected += 1;
                    // A refused action leaves everything as it was.
                    if kind != StepKind::Action {
                        let step = Move {
                            rejected_by: by,
                            ..step
                        };
                        out.push((step, start.clone()));
                    }
                }
                Ran::Outcomes(outcomes) if outcomes.is_empty() => {
                    let text = format!("no outcome satisfies every ensure of `{}`", op.name);
                    let last = Some((step, start.clone()));
                    let none = BTreeMap::new();
                    self.report(FindingKind::NoOutcome, &op.name, &text, &none, node, last);
                }
                Ran::Outcomes(outcomes) => {
                    count.applied += 1;
                    for post in outcomes {
                        self.apply(node, i, op, &pre, post, &start, &step, out)?;
                    }
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        node: usize,
        i: &Instance,
        op: &Operation,
        pre: &[Value],
        post: Vec<Value>,
        start: &State,
        step: &Move,
        out: &mut Vec<(Move, State)>,
    ) -> Result<(), Unsupported> {
        let m = self.m;
        let mut next = start.clone();
        let mut step = step.clone();
        for (p, fill) in op.params.iter().zip(&i.fills) {
            let values = &post[p.base..p.base + p.leaves.len()];
            match fill {
                Fill::Object(o) => {
                    let base = m.objects[*o].base;
                    next.values[base..base + values.len()].clone_from_slice(values);
                }
                Fill::Outgoing => {
                    let (c, _) = op.sends.expect("an outgoing message has a channel");
                    step.sent = Some(values.to_vec());
                    if !next.up[c] && m.channels[c].lose {
                        continue;
                    }
                    if next.queues[c].len() >= m.channels[c].capacity {
                        self.limits
                            .insert(format!("channels.{}.capacity", m.channels[c].name));
                        return Ok(());
                    }
                    next.queues[c].push(values.to_vec());
                    if m.channels[c].reorder {
                        // Order carries no information then.
                        next.queues[c].sort();
                    }
                }
                Fill::Incoming | Fill::Input => {}
            }
        }
        let settled: Vec<Option<Value>> = post.into_iter().map(Some).collect();
        let env = Env {
            pre,
            post: &settled,
        };
        for (id, text, code) in &op.invariants {
            if !code.holds(&env)? {
                let last = Some((step.clone(), next.clone()));
                let none = BTreeMap::new();
                self.report(FindingKind::Property, id, text, &none, node, last);
            }
        }
        out.push((step, next));
        Ok(())
    }

    fn execute(&self, op: &Operation, pre: &[Value]) -> Result<Ran, Unsupported> {
        let at = |id: &str, why: String| format!("`{id}` cannot be executed: {why}");
        let env = Env { pre, post: &[] };
        let mut rejected = Vec::new();
        for (id, code, else_reject) in &op.requires {
            if code.holds(&env).map_err(|e| at(id, e))? {
                continue;
            }
            if !else_reject {
                return Ok(Ran::Unspecified(id.clone()));
            }
            rejected.push(id.clone());
        }
        if !rejected.is_empty() {
            return Ok(Ran::Rejected(rejected));
        }
        let start: Vec<Option<Value>> = pre
            .iter()
            .zip(&op.frame)
            .map(|(v, changes)| (!changes).then(|| v.clone()))
            .collect();
        let mut outcomes = Vec::new();
        let mut open = vec![start];
        while let Some(mut post) = open.pop() {
            while settle(&op.ensures, pre, &mut post).map_err(|e| at(&op.name, e))? {}
            let Some(slot) = post.iter().position(Option::is_none) else {
                let env = Env { pre, post: &post };
                let mut ok = true;
                for e in &op.ensures {
                    ok = ok && e.holds(&env).map_err(|e| at(&op.name, e))?;
                }
                if ok {
                    outcomes.push(post.into_iter().flatten().collect());
                }
                continue;
            };
            let leaf = &op.leaves[slot];
            let Some(domain) = self.m.domain(leaf) else {
                return Err(at(
                    &op.name,
                    format!(
                        "its ensures do not determine `{0}`; list the values it may take under \
                         [domains] as \"{0}\"",
                        leaf.declared
                    ),
                ));
            };
            if open.len() + domain.len() > 4096 {
                return Err(at(&op.name, "it has too many outcomes".to_string()));
            }
            for v in domain.into_iter().rev() {
                let mut post = post.clone();
                post[slot] = Some(v);
                open.push(post);
            }
        }
        Ok(Ran::Outcomes(outcomes))
    }

    // ── Traces ──────────────────────────────────────────────────

    /// The steps to `node`, and one more if given.
    fn trace(&self, node: usize, last: Option<(Move, State)>) -> (Vec<Assigned>, Vec<Step>) {
        let mut path: Vec<(&Move, &State, &State)> = Vec::new();
        let mut at = node;
        while let Some((parent, step)) = &self.nodes[at].from {
            path.push((step, &self.nodes[*parent].state, &self.nodes[at].state));
            at = *parent;
        }
        path.reverse();
        if let Some((step, to)) = &last {
            path.push((step, &self.nodes[node].state, to));
        }
        let m = self.m;
        let assigned = |values: &[Value]| -> Vec<Assigned> {
            let all = m.leaves.iter().zip(values);
            all.map(|((o, l), v)| Assigned {
                path: join(o, &l.path),
                value: m.show(v),
            })
            .collect()
        };
        // Labels of the messages in each channel, oldest first.
        let mut under_way: Vec<Vec<(String, Vec<Value>)>> = vec![Vec::new(); m.channels.len()];
        let mut sent = vec![0; m.channels.len()];
        let mut steps = Vec::new();
        for (n, (step, before, after)) in path.into_iter().enumerate() {
            let message = |c: usize, label: &str, values: &[Value]| Message {
                label: label.to_string(),
                fields: m.channels[c]
                    .message
                    .iter()
                    .zip(values)
                    .map(|(l, v)| Assigned {
                        path: l.path.clone(),
                        value: m.show(v),
                    })
                    .collect(),
            };
            let taken = step.message.as_ref().map(|values| {
                let c = step.channel.expect("a message has a channel");
                let at = under_way[c]
                    .iter()
                    .position(|(_, v)| v == values)
                    .expect("the message was sent");
                let label = under_way[c][at].0.clone();
                if !step.repeats {
                    under_way[c].remove(at);
                }
                message(c, &label, values)
            });
            if step.kind == StepKind::Disconnect {
                let c = step.channel.expect("a channel disconnects");
                if m.channels[c].lose {
                    under_way[c].clear();
                }
            }
            let instance = step.instance.map(|k| &m.instances[k]);
            let op = instance.map(|i| &m.operations[i.operation]);
            let outgoing = step.sent.as_ref().map(|values| {
                let (c, _) = op.and_then(|o| o.sends).expect("a sender");
                sent[c] += 1;
                let label = format!("{}#{}", m.channels[c].name, sent[c]);
                if after.up[c] || !m.channels[c].lose {
                    under_way[c].push((label.clone(), values.clone()));
                }
                message(c, &label, values)
            });
            let mut objects = BTreeMap::new();
            let mut inputs = Vec::new();
            if let (Some(i), Some(op)) = (instance, op) {
                for (p, fill) in op.params.iter().zip(&i.fills) {
                    let label = match fill {
                        Fill::Object(o) => Some(m.objects[*o].name.clone()),
                        Fill::Incoming => taken.as_ref().map(|t| t.label.clone()),
                        Fill::Outgoing => outgoing.as_ref().map(|t| t.label.clone()),
                        Fill::Input => None,
                    };
                    match label {
                        Some(l) => {
                            objects.insert(p.name.clone(), l);
                        }
                        None => {
                            for (k, l) in p.leaves.iter().enumerate() {
                                let slot = p.base + k;
                                let v = step.inputs.iter().find(|(s, _)| *s == slot);
                                if let Some((_, v)) = v.filter(|_| op.reads[slot]) {
                                    inputs.push(Assigned {
                                        path: join(&p.name, &l.path),
                                        value: m.show(v),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            let (pre, post) = (assigned(&before.values), assigned(&after.values));
            steps.push(Step {
                n: n + 1,
                kind: step.kind,
                operation: op.map(|o| o.name.clone()),
                channel: step.channel.map(|c| m.channels[c].name.clone()),
                objects,
                inputs,
                message: taken,
                sent: outgoing,
                repeats: step.repeats,
                rejected_by: step.rejected_by.clone(),
                changes: pre
                    .into_iter()
                    .zip(post)
                    .filter(|(a, b)| a != b)
                    .map(|(a, b)| StateValue {
                        path: a.path,
                        pre: Some(a.value),
                        post: Some(b.value),
                    })
                    .collect(),
                pending: under_way
                    .iter()
                    .flatten()
                    .map(|(label, _)| label.clone())
                    .collect(),
            });
        }
        (assigned(&m.initial), steps)
    }
}
