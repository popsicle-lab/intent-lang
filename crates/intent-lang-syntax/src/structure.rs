//! Structural queries over a parsed program — no SMT, no rendering.
//!
//! - which enums are declared to be a lifecycle (their state machines are
//!   derived in [`crate::lifecycle`]);
//! - **goal coverage**: which intents / safeties no `goal` claims via
//!   `realized_by`;
//! - **example coverage**: which intents carry no `example` block.
//!
//! What a finding means is decided by `intent_lang_core::structure`.
//!
//! State machines exist only for **declared** lifecycles (`@lifecycle enum
//! Status { ... }`), not guessed ones: a file without one has no state
//! machine, which is the correct answer for domains like transfer or sorting.

use crate::ast::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Enums carrying `@lifecycle`, in declaration order.
pub fn lifecycle_enums(program: &Program) -> Vec<String> {
    program
        .declarations
        .iter()
        .filter_map(|d| match &d.node {
            Declaration::Enum(e) if e.is_lifecycle() => Some(e.name.clone()),
            _ => None,
        })
        .collect()
}

// ── Goal / example coverage ──────────────────────────────────

/// What kind of declaration a `realized_by` entry points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RealizableKind {
    Intent,
    Safety,
}

/// An intent / safety that no `goal` claims through `realized_by`.
#[derive(Debug, Clone)]
pub struct Unclaimed {
    pub name: String,
    pub kind: RealizableKind,
    pub span: Span,
}

/// Intents and safeties not referenced by any goal's `realized_by`, in
/// declaration order. A coverage gap: the file states rules nobody asked for,
/// or a goal forgot to list its realizer.
pub fn unclaimed_realizables(program: &Program) -> Vec<Unclaimed> {
    let mut claimed: BTreeSet<&str> = BTreeSet::new();
    for decl in &program.declarations {
        if let Declaration::Goal(g) = &decl.node {
            claimed.extend(g.realized_by.iter().map(|s| s.as_str()));
        }
    }

    let mut out = Vec::new();
    for decl in &program.declarations {
        let (name, kind) = match &decl.node {
            Declaration::Intent(i) => (&i.name, RealizableKind::Intent),
            Declaration::Safety(s) => (&s.name, RealizableKind::Safety),
            _ => continue,
        };
        if !claimed.contains(name.as_str()) {
            out.push(Unclaimed {
                name: name.clone(),
                kind,
                span: decl.span.clone(),
            });
        }
    }
    out
}

/// Intents with no `example` block, in declaration order. Examples are the
/// defense against formalization drift (Z3 checks them against the clauses)
/// and the first batch of acceptance data.
pub fn intents_without_example(program: &Program) -> Vec<(String, Span)> {
    let mut exemplified: BTreeSet<&str> = BTreeSet::new();
    for decl in &program.declarations {
        if let Declaration::Example(e) = &decl.node {
            exemplified.insert(e.intent.as_str());
        }
    }

    program
        .declarations
        .iter()
        .filter_map(|decl| match &decl.node {
            Declaration::Intent(i) if !exemplified.contains(i.name.as_str()) => {
                Some((i.name.clone(), decl.span.clone()))
            }
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(src: &str) -> Program {
        crate::parse(src).expect("parse")
    }

    #[test]
    fn no_lifecycle_annotation_yields_no_machine_to_analyze() {
        // Priority is an ordinary enum, not a lifecycle: analyzing it as one
        // would invent "unreachable state" findings.
        let src = r#"
            enum Priority { Low, High }
            type T { p: Priority }
            intent Raise(t: T) { ensure t.p' == High }
        "#;
        let program = parse(src);
        assert!(lifecycle_enums(&program).is_empty());
    }

    #[test]
    fn unclaimed_realizables_found() {
        let src = r#"
            type A { x: Int }
            goal "g" { realized_by: [Op] }
            intent Op(a: A) { ensure a.x' == a.x + 1 }
            intent Lonely(a: A) { ensure a.x' == a.x + 1 }
        "#;
        let unclaimed = unclaimed_realizables(&parse(src));
        assert_eq!(unclaimed.len(), 1);
        assert_eq!(unclaimed[0].name, "Lonely");
        assert_eq!(unclaimed[0].kind, RealizableKind::Intent);
    }

    #[test]
    fn intents_without_example_found() {
        let src = r#"
            type A { x: Int }
            intent Op(a: A) { ensure a.x' == a.x + 1 }
            intent Bare(a: A) { ensure a.x' == a.x + 2 }
            example Op "bump" { given: { a.x: 1 } expect: { a.x': 2 } }
        "#;
        let bare = intents_without_example(&parse(src));
        assert_eq!(bare.len(), 1);
        assert_eq!(bare[0].0, "Bare");
    }
}
