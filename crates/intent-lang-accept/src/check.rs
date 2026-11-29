//! `intent accept check` — static validation of a binding file (R11).
//!
//! A binding names intents, types and state of an `.intent` file. When the
//! requirements are renamed or split, the old names silently turn into dead
//! entries and the renamed intents silently lose their operation binding:
//! acceptance coverage shrinks with nothing red. This check finds both
//! without starting the system under test or any language toolchain.

use std::collections::{BTreeMap, BTreeSet};

use intent_lang_core::analysis::{intent_lifecycle, Lifecycle};
use intent_lang_syntax::ast::{Declaration, Program};
use serde::Serialize;

use crate::binding::Binding;

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    /// `error` | `warning`
    pub level: &'static str,
    pub code: &'static str,
    /// The binding entry, e.g. `ops.Transfer`, `state."Account.nope"`.
    pub entry: String,
    pub message: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CheckSummary {
    pub ops_bound: usize,
    pub manual: usize,
    /// Intents with neither an `ops` nor a `manual` entry.
    pub unbound_intents: Vec<String>,
    /// Entries that name nothing in the requirements.
    pub dead_entries: usize,
    pub errors: usize,
    pub warnings: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BindingCheck {
    pub findings: Vec<Finding>,
    pub summary: CheckSummary,
    pub ok: bool,
}

/// `{name}` placeholders of a template.
pub fn placeholders(template: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut rest = template;
    while let Some(i) = rest.find('{') {
        rest = &rest[i + 1..];
        let Some(j) = rest.find('}') else { break };
        let name = &rest[..j];
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            out.insert(name.to_string());
        }
        rest = &rest[j + 1..];
    }
    out
}

/// Check `binding` against `prog` (the flattened program, so imported
/// types are bindable). `strict` makes unbound intents errors.
///
/// - `B0001` `ops.X`: no intent `X`;
/// - `B0002` `types.T`: no type `T`;
/// - `B0003` a template placeholder that is not a field / parameter;
/// - `B0004` `state."T.f"`: no type `T` or no field `f`;
/// - `B0005` a `@tobe` / unannotated intent with neither `ops` nor `manual`
///   (warning; error under `strict`);
/// - `B0006` `manual.X`: no intent `X`, or `X` also has an `ops` entry.
pub fn check_binding(prog: &Program, binding: &Binding, strict: bool) -> BindingCheck {
    let mut intents: BTreeMap<&str, (Vec<&str>, Lifecycle)> = BTreeMap::new();
    let mut types: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for d in &prog.declarations {
        match &d.node {
            Declaration::Intent(i) => {
                intents.insert(
                    &i.name,
                    (
                        i.params.iter().map(|p| p.name.as_str()).collect(),
                        intent_lifecycle(i),
                    ),
                );
            }
            Declaration::Type(t) => {
                types.insert(&t.name, t.fields.iter().map(|f| f.name.as_str()).collect());
            }
            _ => {}
        }
    }

    let mut findings = Vec::new();
    let mut dead = 0;
    let error = |code, entry: String, message: String| Finding {
        level: "error",
        code,
        entry,
        message,
    };

    for (name, op) in &binding.ops {
        let entry = format!("ops.{name}");
        match intents.get(name.as_str()) {
            None => {
                dead += 1;
                findings.push(error(
                    "B0001",
                    entry,
                    format!("no intent `{name}` in the requirements"),
                ));
            }
            Some((params, _)) => {
                for p in placeholders(&op.call) {
                    if !params.contains(&p.as_str()) {
                        findings.push(error(
                            "B0003",
                            entry.clone(),
                            format!(
                                "`{{{p}}}` in `call` is not a parameter of `{name}` ({})",
                                params.join(", ")
                            ),
                        ));
                    }
                }
            }
        }
    }
    for (name, t) in &binding.types {
        let entry = format!("types.{name}");
        match types.get(name.as_str()) {
            None => {
                dead += 1;
                findings.push(error(
                    "B0002",
                    entry,
                    format!("no type `{name}` in the requirements"),
                ));
            }
            Some(fields) => {
                for p in placeholders(&t.construct) {
                    if !fields.contains(p.as_str()) {
                        findings.push(error(
                            "B0003",
                            entry.clone(),
                            format!("`{{{p}}}` in `construct` is not a field of `{name}`"),
                        ));
                    }
                }
            }
        }
    }
    for (key, s) in &binding.state {
        let entry = format!("state.\"{key}\"");
        let (ty, field) = key.split_once('.').unwrap_or((key.as_str(), ""));
        match types.get(ty) {
            None => {
                dead += 1;
                findings.push(error(
                    "B0004",
                    entry,
                    format!("no type `{ty}` in the requirements"),
                ));
            }
            Some(fields) if !fields.contains(field) => {
                dead += 1;
                findings.push(error(
                    "B0004",
                    entry,
                    format!("type `{ty}` has no field `{field}`"),
                ));
            }
            Some(_) => {
                for p in placeholders(&s.read) {
                    if p != "self" {
                        findings.push(error(
                            "B0003",
                            entry.clone(),
                            format!("`{{{p}}}` in `read` — only `{{self}}` is available"),
                        ));
                    }
                }
            }
        }
    }
    for name in binding.manual.keys() {
        let entry = format!("manual.{name}");
        if !intents.contains_key(name.as_str()) {
            dead += 1;
            findings.push(error(
                "B0006",
                entry,
                format!("no intent `{name}` in the requirements"),
            ));
        } else if binding.ops.contains_key(name) {
            findings.push(error(
                "B0006",
                entry,
                format!("`{name}` has both an `ops` and a `manual` entry"),
            ));
        }
    }

    let mut unbound = Vec::new();
    for (name, (_, lc)) in &intents {
        if *lc == Lifecycle::AsIs
            || binding.ops.contains_key(*name)
            || binding.manual.contains_key(*name)
        {
            continue;
        }
        unbound.push(name.to_string());
        findings.push(Finding {
            level: if strict { "error" } else { "warning" },
            code: "B0005",
            entry: format!("ops.{name}"),
            message: format!(
                "intent `{name}` has no `ops` binding and no `manual` entry — its clauses would silently become manual items"
            ),
        });
    }

    let errors = findings.iter().filter(|f| f.level == "error").count();
    let warnings = findings.len() - errors;
    BindingCheck {
        summary: CheckSummary {
            ops_bound: binding
                .ops
                .keys()
                .filter(|k| intents.contains_key(k.as_str()))
                .count(),
            manual: binding.manual.len(),
            unbound_intents: unbound,
            dead_entries: dead,
            errors,
            warnings,
        },
        ok: errors == 0,
        findings,
    }
}
