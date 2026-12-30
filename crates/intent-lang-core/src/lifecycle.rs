//! The state machines of a program: the moves of
//! [`intent_lang_syntax::lifecycle`] merged over every file that uses a
//! type, with what is known about where a life starts and ends.
//!
//! Reachability here is over the graph of moves the clauses allow. It does
//! not say that the conditions along a path can be met together, nor that a
//! running system stays within the graph.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use intent_lang_syntax::ast::*;
use intent_lang_syntax::lifecycle::{lifecycle_moves, Source, Target};
use serde::Serialize;

use crate::analysis::{expr_to_text, intent_lifecycle, Lifecycle};
use crate::program::{line_col, rename_idents, EnumOrigin, ResolvedFile};

/// The life of one field of one type.
#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    /// `Ticket.status`; with the file in front when two types of the program
    /// share the name.
    pub id: String,
    pub entity: DeclRef,
    pub field: String,
    #[serde(rename = "enum")]
    pub state_enum: DeclRef,
    /// Every variant, as declared.
    pub states: Vec<State>,
    pub initial: Ends,
    pub terminal: Ends,
    pub transitions: Vec<Transition>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct DeclRef {
    pub name: String,
    pub file: String,
}

/// `None` is "the requirements do not tell".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct State {
    pub name: String,
    pub initial: Option<bool>,
    pub terminal: Option<bool>,
    /// From an initial state, over the transitions.
    pub reachable: Option<bool>,
}

/// Where lives start or end.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ends {
    pub states: Vec<String>,
    pub basis: Basis,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Basis {
    /// `@lifecycle(initial: …, terminal: …)`.
    Declared,
    /// Initial: set by an operation that requires no state before. Terminal:
    /// no operation leaves it.
    Derived,
    /// Nothing in the requirements tells.
    None,
}

#[derive(Debug, Clone, Serialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub from: Option<String>,
    pub to: Option<String>,
    /// The intent.
    pub operation: String,
    /// `tobe`, `asis` or `current`.
    pub lifecycle: Lifecycle,
    pub file: String,
    pub line: usize,
    /// The parameter's field: `t.status`.
    pub path: String,
    /// What must hold beside `from` for this move, when the `ensure` is
    /// conditional.
    pub condition: Option<String>,
    pub clauses: TransitionClauses,
    /// Why `from` or `to` is null.
    pub reason: Option<String>,
}

/// Clause IDs.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TransitionClauses {
    /// The `require`s that name the source state.
    pub source: Vec<String>,
    /// The `ensure`s that name the new one.
    pub target: Vec<String>,
    /// The operation's other `require`s, which must hold too.
    pub guards: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransitionKind {
    Move,
    /// The operation leaves the state as it is, explicitly.
    Stay,
    /// Sets the state without requiring one: it creates the entity, or
    /// applies in every state. The clauses do not tell which.
    Entry,
    /// The source or the target could not be read off the clauses.
    Undetermined,
}

const ENTRY: &str = "no require names a source state: the operation creates the entity, \
                     or applies in every state";

struct Names<'a> {
    /// resolved type → (file, declared name)
    types: HashMap<&'a str, (&'a Path, &'a str)>,
    /// resolved variant → declared
    variants: HashMap<&'a str, &'a str>,
}

fn names(f: &ResolvedFile) -> Names<'_> {
    let own = f.own_decls().iter().filter_map(|d| match &d.node {
        Declaration::Type(t) => Some(t.name.as_str()),
        Declaration::Enum(e) => Some(e.name.as_str()),
        _ => None,
    });
    let foreign = f.foreign.iter();
    Names {
        types: own
            .map(|n| (n, (f.path.as_path(), n)))
            .chain(foreign.map(|s| (s.canonical.as_str(), (s.module.as_path(), s.name.as_str()))))
            .collect(),
        variants: f
            .enums
            .iter()
            .flat_map(|e| e.variants.iter().map(|(v, c)| (c.as_str(), v.as_str())))
            .collect(),
    }
}

/// `file` of a reference as reports write it.
fn show(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// The machines of one flattened program, every declaration taken as its own.
pub fn machines_of(program: &Program) -> Vec<Machine> {
    let enums = program.declarations.iter().filter_map(|d| match &d.node {
        Declaration::Enum(e) => Some(EnumOrigin {
            canonical: e.name.clone(),
            module: PathBuf::new(),
            name: e.name.clone(),
            variants: e.variants.iter().map(|v| (v.clone(), v.clone())).collect(),
            lifecycle: e.is_lifecycle(),
            imported: false,
        }),
        _ => None,
    });
    machines(&[ResolvedFile {
        path: PathBuf::new(),
        source: String::new(),
        ast: program.clone(),
        program: program.clone(),
        imported_decls: 0,
        imports: Vec::new(),
        foreign: Vec::new(),
        enums: enums.collect(),
        diagnostics: Vec::new(),
    }])
}

/// Every machine of the files, in the order of the declaring file and type.
pub fn machines(files: &[ResolvedFile]) -> Vec<Machine> {
    type Key = (PathBuf, String, usize);
    let mut found: BTreeMap<Key, Machine> = BTreeMap::new();
    for f in files {
        let names = names(f);
        let lookup = |n: &str| {
            let (file, name) = names.types.get(n).copied().unwrap_or((&f.path, n));
            (file.to_path_buf(), name.to_string())
        };
        // Lifecycle fields of every type this file sees.
        let lifecycle: BTreeMap<&str, &EnumDecl> = f
            .program
            .declarations
            .iter()
            .filter_map(|d| match &d.node {
                Declaration::Enum(e) if e.is_lifecycle() => Some((e.name.as_str(), e)),
                _ => None,
            })
            .collect();
        for d in &f.program.declarations {
            let Declaration::Type(t) = &d.node else {
                continue;
            };
            for (n, field) in t.fields.iter().enumerate() {
                let TypeExpr::Named(ty) = &field.ty else {
                    continue;
                };
                let Some(e) = lifecycle.get(ty.as_str()) else {
                    continue;
                };
                let (file, entity) = lookup(&t.name);
                found
                    .entry((file.clone(), entity.clone(), n))
                    .or_insert_with(|| {
                        let (enum_file, enum_name) = lookup(&e.name);
                        let declared = |v: &String| {
                            let v = names.variants.get(v.as_str()).copied();
                            v.map_or_else(String::new, str::to_string)
                        };
                        let states: Vec<String> = e.variants.iter().map(declared).collect();
                        new_machine(
                            DeclRef {
                                name: entity,
                                file: show(&file),
                            },
                            &field.name,
                            DeclRef {
                                name: enum_name,
                                file: show(&enum_file),
                            },
                            &states,
                            &e.annotations,
                        )
                    });
            }
        }
        for d in f.own_decls() {
            let Declaration::Intent(intent) = &d.node else {
                continue;
            };
            let line = line_col(&f.source, d.span.start).0;
            for moves in lifecycle_moves(&f.program, intent) {
                let (file, entity) = lookup(&moves.owner);
                let machine = found
                    .iter_mut()
                    .find(|((p, e, _), m)| *p == file && *e == entity && m.field == moves.field)
                    .map(|(_, m)| m)
                    .expect("the type is visible to the file");
                for m in &moves.moves {
                    let at = Transition {
                        kind: TransitionKind::Undetermined,
                        from: None,
                        to: None,
                        operation: intent.name.clone(),
                        lifecycle: intent_lifecycle(intent),
                        file: show(&f.path),
                        line,
                        path: moves.path.clone(),
                        condition: m.condition.as_ref().map(|c| {
                            let mut c = c.clone();
                            rename_idents(&mut c, &names.variants);
                            expr_to_text(&c)
                        }),
                        clauses: clause_ids(intent, &m.source_clauses, &m.target_clauses),
                        reason: None,
                    };
                    machine
                        .transitions
                        .extend(edges(&at, &m.source, &m.target, &names.variants));
                }
            }
        }
    }
    let mut out: Vec<Machine> = found.into_values().collect();
    for m in &mut out {
        settle(m);
    }
    let ids: Vec<String> = out.iter().map(|m| m.id.clone()).collect();
    for m in &mut out {
        if ids.iter().filter(|i| **i == m.id).count() > 1 {
            m.id = format!("{}#{}", m.entity.file, m.id);
        }
    }
    out
}

fn new_machine(
    entity: DeclRef,
    field: &str,
    state_enum: DeclRef,
    states: &[String],
    annotations: &[Annotation],
) -> Machine {
    let declared = |end: &str| {
        let states = declared_ends(annotations, end);
        Ends {
            basis: if states.is_empty() {
                Basis::None
            } else {
                Basis::Declared
            },
            states,
        }
    };
    Machine {
        id: format!("{}.{field}", entity.name),
        entity,
        field: field.to_string(),
        state_enum,
        states: states
            .iter()
            .map(|s| State {
                name: s.clone(),
                initial: None,
                terminal: None,
                reachable: None,
            })
            .collect(),
        initial: declared("initial"),
        terminal: declared("terminal"),
        transitions: Vec::new(),
    }
}

/// The states `@lifecycle(initial: A, terminal: B, terminal: C)` names for
/// `end`.
pub fn declared_ends(annotations: &[Annotation], end: &str) -> Vec<String> {
    annotations
        .iter()
        .filter(|a| a.name == "lifecycle")
        .flat_map(|a| &a.args)
        .filter_map(|arg| match arg {
            AnnotationArg::Named(k, e) if k == end => match &e.node {
                Expr::Ident(v) => Some(v.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn clause_ids(intent: &IntentDecl, source: &[usize], target: &[usize]) -> TransitionClauses {
    let mut out = TransitionClauses::default();
    let mut counters: BTreeMap<&str, usize> = BTreeMap::new();
    for (i, c) in intent.clauses.iter().enumerate() {
        let n = counters.entry(c.node.kind.keyword()).or_default();
        let id = c.node.stable_id(&intent.name, *n);
        *n += 1;
        if source.contains(&i) {
            out.source.push(id);
        } else if target.contains(&i) {
            out.target.push(id);
        } else if c.node.kind == ClauseKind::Require {
            out.guards.push(id);
        }
    }
    out
}

/// One transition per source state.
fn edges(
    at: &Transition,
    source: &Source,
    target: &Target,
    variants: &HashMap<&str, &str>,
) -> Vec<Transition> {
    let name = |v: &String| {
        variants
            .get(v.as_str())
            .map_or(v.clone(), |d| d.to_string())
    };
    let (to, unknown_target) = match target {
        Target::State(v) => (Some(name(v)), None),
        Target::Undetermined(why) => (None, Some(why.clone())),
    };
    let edge = |from: Option<String>, unknown_source: Option<String>| {
        let kind = match (&from, &to) {
            (Some(a), Some(b)) if a == b => TransitionKind::Stay,
            (Some(_), Some(_)) => TransitionKind::Move,
            (None, Some(_)) if matches!(source, Source::Unmentioned) => TransitionKind::Entry,
            _ => TransitionKind::Undetermined,
        };
        Transition {
            kind,
            from,
            to: to.clone(),
            reason: unknown_source.or(unknown_target.clone()),
            ..at.clone()
        }
    };
    match source {
        Source::States(s) => s.iter().map(|s| edge(Some(name(s)), None)).collect(),
        Source::Unmentioned => vec![edge(None, Some(ENTRY.to_string()))],
        Source::Undetermined { reason, mentioned } => {
            let named: Vec<String> = mentioned.iter().map(name).collect();
            vec![edge(
                None,
                Some(if named.is_empty() {
                    reason.clone()
                } else {
                    format!("{reason}; it names {}", named.join(", "))
                }),
            )]
        }
    }
}

/// Fill in ends and reachability once all transitions are known.
fn settle(m: &mut Machine) {
    let order: Vec<String> = m.states.iter().map(|s| s.name.clone()).collect();
    m.transitions.sort_by_key(|t| {
        let at = |s: &Option<String>| s.as_ref().map(|s| order.iter().position(|o| o == s));
        (at(&t.from), at(&t.to), t.operation.clone(), t.path.clone())
    });
    m.transitions.dedup_by(|a, b| {
        a.operation == b.operation
            && a.path == b.path
            && a.from == b.from
            && a.to == b.to
            && a.condition == b.condition
            && a.clauses.target == b.clauses.target
    });
    if m.transitions.is_empty() && m.initial.basis == Basis::None {
        return;
    }
    let in_order = |set: &BTreeSet<&str>| -> Vec<String> {
        order
            .iter()
            .filter(|s| set.contains(s.as_str()))
            .cloned()
            .collect()
    };
    if m.initial.basis == Basis::None {
        let entries: BTreeSet<&str> = entry_states(m).collect();
        if !entries.is_empty() {
            m.initial = Ends {
                states: in_order(&entries),
                basis: Basis::Derived,
            };
        }
    }
    let unknown_source = m
        .transitions
        .iter()
        .any(|t| t.from.is_none() && t.kind == TransitionKind::Undetermined);
    let leaves: BTreeSet<&str> = m
        .transitions
        .iter()
        .filter(|t| t.kind != TransitionKind::Stay)
        .filter_map(|t| t.from.as_deref())
        .collect();
    let involved: BTreeSet<&str> = m
        .transitions
        .iter()
        .flat_map(|t| t.from.iter().chain(&t.to))
        .map(String::as_str)
        .collect();
    if m.terminal.basis == Basis::None && !unknown_source {
        let ends: BTreeSet<&str> = involved.difference(&leaves).copied().collect();
        if !ends.is_empty() {
            m.terminal = Ends {
                states: in_order(&ends),
                basis: Basis::Derived,
            };
        }
    }

    let mut reached: BTreeSet<String> = m.initial.states.iter().cloned().collect();
    reached.extend(entry_states(m).map(str::to_string));
    let mut open: Vec<String> = reached.iter().cloned().collect();
    while let Some(s) = open.pop() {
        for t in &m.transitions {
            if t.from.as_ref() == Some(&s) {
                if let Some(to) = t.to.clone().filter(|to| !reached.contains(to)) {
                    reached.insert(to.clone());
                    open.push(to);
                }
            }
        }
    }
    let unknown_target = m
        .transitions
        .iter()
        .any(|t| t.kind == TransitionKind::Undetermined);
    let started = m.initial.basis != Basis::None;
    let (initial, terminal) = (m.initial.clone(), m.terminal.clone());
    for s in &mut m.states {
        s.initial = started.then(|| initial.states.contains(&s.name));
        s.terminal = match terminal.basis {
            Basis::None if leaves.contains(s.name.as_str()) => Some(false),
            Basis::None => None,
            _ => Some(terminal.states.contains(&s.name)),
        };
        s.reachable = if reached.contains(&s.name) {
            Some(true)
        } else {
            (started && !unknown_target).then_some(false)
        };
    }
}

/// States an operation sets without requiring one before.
fn entry_states(m: &Machine) -> impl Iterator<Item = &str> {
    m.transitions
        .iter()
        .filter(|t| t.kind == TransitionKind::Entry)
        .filter_map(|t| t.to.as_deref())
}

impl Machine {
    /// Entry states that `@lifecycle(initial: …)` does not name, or all of
    /// them without one.
    pub fn undeclared_entries(&self) -> Vec<(&str, &str)> {
        let declared = self.initial.basis == Basis::Declared;
        self.transitions
            .iter()
            .filter(|t| t.kind == TransitionKind::Entry)
            .filter_map(|t| Some((t.to.as_deref()?, t.operation.as_str())))
            .filter(|(s, _)| !declared || !self.initial.states.iter().any(|i| i == s))
            .collect()
    }

    /// States some transition involves.
    fn involved(&self) -> BTreeSet<&str> {
        self.transitions
            .iter()
            .flat_map(|t| t.from.iter().chain(&t.to))
            .map(String::as_str)
            .collect()
    }

    /// States with a life but no way into it.
    pub fn unreachable(&self) -> Vec<&str> {
        let involved = self.involved();
        self.states
            .iter()
            .filter(|s| s.reachable == Some(false) && involved.contains(s.name.as_str()))
            .map(|s| s.name.as_str())
            .collect()
    }

    /// States from which no terminal state can be reached. Empty when the
    /// terminal states or some targets are not known.
    pub fn trapped(&self) -> Vec<&str> {
        let unknown = |t: &Transition| t.kind == TransitionKind::Undetermined;
        if self.terminal.basis == Basis::None || self.transitions.iter().any(unknown) {
            return Vec::new();
        }
        let mut ends: BTreeSet<&str> = self.terminal.states.iter().map(String::as_str).collect();
        loop {
            let before = ends.len();
            for t in &self.transitions {
                if let (Some(from), Some(to)) = (&t.from, &t.to) {
                    if ends.contains(to.as_str()) {
                        ends.insert(from);
                    }
                }
            }
            if ends.len() == before {
                break;
            }
        }
        let involved = self.involved();
        self.states
            .iter()
            .map(|s| s.name.as_str())
            .filter(|s| involved.contains(s) && !ends.contains(s))
            .collect()
    }

    /// Operations that unconditionally set the field to several states at
    /// once, from the same path: `(operation, states)`.
    pub fn conflicts(&self) -> Vec<(&str, Vec<&str>)> {
        let mut sets: BTreeMap<(&str, &str), BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
        for t in &self.transitions {
            let (None, Some(to)) = (&t.condition, &t.to) else {
                continue;
            };
            // Two alternatives of one clause are a choice, not a conflict.
            let clause = t.clauses.target.first().map_or("", String::as_str);
            sets.entry((&t.operation, &t.path))
                .or_default()
                .entry(clause)
                .or_default()
                .insert(to);
        }
        sets.into_iter()
            .filter_map(|((op, _), by_clause)| {
                let common = by_clause
                    .values()
                    .cloned()
                    .reduce(|a, b| &a & &b)
                    .unwrap_or_default();
                let all: BTreeSet<&str> = by_clause.values().flatten().copied().collect();
                (by_clause.len() > 1 && common.is_empty()).then(|| (op, all.into_iter().collect()))
            })
            .collect()
    }
}
