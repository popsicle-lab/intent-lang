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

use crate::binding::{Adapter, Binding, RejectSignal};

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

/// `{name}` placeholders of a template. Braces of the target language
/// (`Account { owner: {owner} }`) are not placeholders: only `{` directly
/// followed by an identifier and `}` is.
pub fn placeholders(template: &str) -> BTreeSet<String> {
    template
        .split('{')
        .skip(1)
        .filter_map(|after| {
            let (name, _) = after.split_once('}')?;
            let is_ident =
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            is_ident.then(|| name.to_string())
        })
        .collect()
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
/// - `B0006` `manual.X`: no intent `X`, or `X` also has an `ops` entry;
/// - `B0007` a form the adapter cannot generate: a `reject_signal` of
///   another adapter, or an `async` fixture under `go-test`.
///
/// `{world}` is available in every template except `fixture.setup` when
/// the binding declares a `[fixture]`.
pub fn check_binding(prog: &Program, binding: &Binding, strict: bool) -> BindingCheck {
    let mut intents: BTreeMap<&str, (Vec<&str>, Lifecycle)> = BTreeMap::new();
    let mut types: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut enums: BTreeSet<&str> = BTreeSet::new();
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
            Declaration::Enum(e) => {
                enums.insert(&e.name);
            }
            _ => {}
        }
    }
    let world = binding.fixture.is_some();
    let adapter = binding.meta.adapter;

    let mut findings = Vec::new();
    let mut dead = 0;
    let error = |code, entry: String, message: String| Finding {
        level: "error",
        code,
        entry,
        message,
    };

    if let Some(e) = &binding.environment {
        for (key, template) in [("disconnect", &e.disconnect), ("reconnect", &e.reconnect)] {
            for p in template.iter().flat_map(|t| placeholders(t)) {
                if !(p == "channel" || world && p == "world") {
                    findings.push(error(
                        "B0003",
                        format!("environment.{key}"),
                        format!("`{{{p}}}` is not available here; `{{channel}}` is"),
                    ));
                }
            }
        }
    }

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
                    if !(params.contains(&p.as_str()) || world && p == "world") {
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
                if let Some(signal) = &op.reject {
                    if signal.adapter() != adapter {
                        findings.push(error(
                            "B0007",
                            entry.clone(),
                            format!(
                                "this reject_signal form belongs to the `{}` adapter, the binding uses `{adapter}`",
                                signal.adapter()
                            ),
                        ));
                    }
                    if let RejectSignal::ReturnsError { pattern } = signal {
                        for p in placeholders(pattern) {
                            if !(p == "result" || world && p == "world") {
                                findings.push(error(
                                    "B0003",
                                    entry.clone(),
                                    format!("`{{{p}}}` in `reject_signal` — only `{{result}}` is available"),
                                ));
                            }
                        }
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
                    if !(fields.contains(p.as_str()) || world && p == "world") {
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
                    if !(p == "self" || world && p == "world") {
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
    for (name, e) in &binding.enums {
        let entry = format!("enums.{name}");
        if !enums.contains(name.as_str()) {
            dead += 1;
            findings.push(error(
                "B0002",
                entry,
                format!("no enum `{name}` in the requirements"),
            ));
            continue;
        }
        for p in placeholders(&e.variant) {
            if p != "variant" {
                findings.push(error(
                    "B0003",
                    entry.clone(),
                    format!("`{{{p}}}` in `variant` — only `{{variant}}` is available"),
                ));
            }
        }
    }
    if let Some(fixture) = &binding.fixture {
        for p in placeholders(&fixture.setup) {
            findings.push(error(
                "B0003",
                "fixture.setup".to_string(),
                format!("`{{{p}}}` in `setup` — setup creates the world and has no placeholders"),
            ));
        }
        for p in fixture.teardown.iter().flat_map(|t| placeholders(t)) {
            if p != "world" {
                findings.push(error(
                    "B0003",
                    "fixture.teardown".to_string(),
                    format!("`{{{p}}}` in `teardown` — only `{{world}}` is available"),
                ));
            }
        }
        if fixture.is_async && adapter == Adapter::GoTest {
            findings.push(error(
                "B0007",
                "fixture.async".to_string(),
                "`go-test` has no asynchronous tests; block inside the fixture instead".to_string(),
            ));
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

impl BindingCheck {
    /// Add findings from other checks (external coverage tags) and recount.
    pub fn with_findings(mut self, extra: Vec<Finding>) -> Self {
        self.findings.extend(extra);
        self.summary.errors = self.findings.iter().filter(|f| f.level == "error").count();
        self.summary.warnings = self.findings.len() - self.summary.errors;
        self.ok = self.summary.errors == 0;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::placeholders;

    #[test]
    fn placeholders_skip_target_language_braces() {
        let found = placeholders("Account { owner: {owner}.to_string(), balance: {balance} }");
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            vec!["balance".to_string(), "owner".to_string()]
        );
        let go = placeholders("&Account{Owner: {owner}, Active: {active}}");
        assert_eq!(
            go.into_iter().collect::<Vec<_>>(),
            vec!["active".to_string(), "owner".to_string()]
        );
    }
}
