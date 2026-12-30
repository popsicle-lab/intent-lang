//! Annotation names and placement (R4).
//!
//! Annotations are requirement metadata: `@tobe` / `@asis` decide whether an
//! intent is verified, `@source` traces it to a decision, `@concept` ties a
//! type to an external vocabulary. A misspelled `@tobe` silently makes an
//! intent unannotated and a stray `@asis` silently skips it, so names and
//! placement are checked. Arguments are not interpreted, except that
//! `@concept` and `@id` must carry exactly one string.

use intent_lang_syntax::ast::*;

use crate::{DiagLevel, Diagnostic};

/// Where an annotation may appear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    Type,
    Enum,
    Function,
    Intent,
    Safety,
    Theorem,
    Axiom,
    Goal,
    Coverage,
    Example,
    Product,
}

impl Site {
    fn keyword(self) -> &'static str {
        match self {
            Site::Type => "type",
            Site::Enum => "enum",
            Site::Function => "function",
            Site::Intent => "intent",
            Site::Safety => "safety",
            Site::Theorem => "theorem",
            Site::Axiom => "axiom",
            Site::Goal => "goal",
            Site::Coverage => "coverage",
            Site::Example => "example",
            Site::Product => "product",
        }
    }
}

/// The built-in annotations and where each may appear (`None` = anywhere).
pub const KNOWN: &[(&str, Option<&[Site]>)] = &[
    ("tobe", Some(&[Site::Intent])),
    ("asis", Some(&[Site::Intent])),
    ("source", None),
    ("doc", None),
    ("capability", Some(&[Site::Goal])),
    ("guardrail", Some(&[Site::Goal])),
    ("lifecycle", Some(&[Site::Enum])),
    ("concept", Some(&[Site::Type, Site::Enum])),
    ("id", Some(&[Site::Goal])),
];

/// The annotations of a declaration and its site.
pub fn annotations_of(d: &Declaration) -> Option<(Site, &[Annotation])> {
    Some(match d {
        Declaration::Type(t) => (Site::Type, &t.annotations),
        Declaration::Enum(e) => (Site::Enum, &e.annotations),
        Declaration::Function(f) => (Site::Function, &f.annotations),
        Declaration::Intent(i) => (Site::Intent, &i.annotations),
        Declaration::Safety(s) => (Site::Safety, &s.annotations),
        Declaration::Theorem(t) => (Site::Theorem, &t.annotations),
        Declaration::Axiom(a) => (Site::Axiom, &a.annotations),
        Declaration::Goal(g) => (Site::Goal, &g.annotations),
        Declaration::Coverage(c) => (Site::Coverage, &c.annotations),
        Declaration::Example(e) => (Site::Example, &e.annotations),
        Declaration::Product(p) => (Site::Product, &p.annotations),
        Declaration::Import(_) => return None,
    })
}

/// The `@concept("…")` id of a type or enum, if any.
pub fn concept_of(annotations: &[Annotation]) -> Option<String> {
    single_string(annotations, "concept")
}

/// The `@id("…")` of a goal: what identifies it when its name, which is
/// prose, is reworded.
pub fn goal_id(g: &GoalDecl) -> Option<String> {
    single_string(&g.annotations, "id")
}

/// `@capability("…")` or `@guardrail("…")` on a goal.
pub struct GoalMark {
    /// `capability` or `guardrail`.
    pub kind: String,
    /// The capability the goal belongs to.
    pub group: Option<String>,
}

pub fn goal_mark(g: &GoalDecl) -> Option<GoalMark> {
    let a = g
        .annotations
        .iter()
        .find(|a| a.name == "capability" || a.name == "guardrail")?;
    let group = match a.args.first() {
        Some(AnnotationArg::Positional(e)) => match &e.node {
            Expr::StringLit(s) => Some(s.clone()),
            _ => Some(crate::analysis::expr_to_text(e)),
        },
        _ => None,
    };
    Some(GoalMark {
        kind: a.name.clone(),
        group,
    })
}

/// The argument of annotation `name` when it is exactly one string.
fn single_string(annotations: &[Annotation], name: &str) -> Option<String> {
    annotations
        .iter()
        .find(|a| a.name == name)
        .and_then(|a| match a.args.as_slice() {
            [AnnotationArg::Positional(e)] => match &e.node {
                Expr::StringLit(s) => Some(s.clone()),
                _ => None,
            },
            _ => None,
        })
}

fn decl_name(d: &Declaration) -> String {
    match d {
        Declaration::Type(t) => t.name.clone(),
        Declaration::Enum(e) => e.name.clone(),
        Declaration::Function(f) => f.name.clone(),
        Declaration::Intent(i) => i.name.clone(),
        Declaration::Safety(s) => s.name.clone(),
        Declaration::Theorem(t) => t.name.clone(),
        Declaration::Axiom(a) => a.name.clone(),
        Declaration::Goal(g) => g.name.clone(),
        Declaration::Coverage(c) => c.name.clone(),
        Declaration::Example(e) => e.intent.clone(),
        Declaration::Product(p) => p.name.clone(),
        Declaration::Import(_) => String::new(),
    }
}

/// Check annotation names and placement over `decls`. `extra` are
/// project-defined names, allowed anywhere.
///
/// - `W0013` unknown annotation name;
/// - `W0014` known annotation in the wrong place, or `@concept` without
///   exactly one string argument;
/// - `E0015` `@asis` and `@tobe` on the same intent;
/// - `E0014` two goals of `decls` with the same `@id`.
pub fn check_annotations(decls: &[Spanned<Declaration>], extra: &[String]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let mut ids = std::collections::BTreeSet::new();
    let warn = |code: &str, message: String, span: &Span, notes: Vec<String>| Diagnostic {
        level: DiagLevel::Warning,
        code: code.to_string(),
        message,
        span: span.clone(),
        notes,
    };
    for d in decls {
        let Some((site, anns)) = annotations_of(&d.node) else {
            continue;
        };
        let name = decl_name(&d.node);
        if let Declaration::Goal(g) = &d.node {
            if let Some(id) = goal_id(g).filter(|id| !ids.insert(id.clone())) {
                out.push(duplicate_goal_id(&id, &d.span));
            }
        }
        for a in anns {
            match KNOWN.iter().find(|(n, _)| *n == a.name) {
                None if extra.iter().any(|e| *e == a.name) => {}
                None => out.push(warn(
                    "W0013",
                    format!("unknown annotation `@{}` on {} `{name}`", a.name, site.keyword()),
                    &d.span,
                    vec![format!(
                        "known annotations: {}; a project adds its own with `--allow-annotation <name>`",
                        KNOWN.iter().map(|(n, _)| format!("@{n}")).collect::<Vec<_>>().join(", ")
                    )],
                )),
                Some((_, Some(sites))) if !sites.contains(&site) => out.push(warn(
                    "W0014",
                    format!("`@{}` has no effect on {} `{name}`", a.name, site.keyword()),
                    &d.span,
                    vec![format!(
                        "`@{}` belongs on: {}",
                        a.name,
                        sites.iter().map(|s| s.keyword()).collect::<Vec<_>>().join(", ")
                    )],
                )),
                Some(_) => {}
            }
            if ["concept", "id"].contains(&a.name.as_str())
                && single_string(std::slice::from_ref(a), &a.name).is_none()
            {
                out.push(warn(
                    "W0014",
                    format!(
                        "`@{}` on {} `{name}` needs exactly one string argument",
                        a.name,
                        site.keyword()
                    ),
                    &d.span,
                    vec![format!("e.g. `@{}(\"catalog.Product\")`", a.name)],
                ));
            }
        }
        if let Declaration::Enum(e) = &d.node {
            let args = anns
                .iter()
                .filter(|a| a.name == "lifecycle")
                .flat_map(|a| &a.args);
            for arg in args {
                let known = match arg {
                    AnnotationArg::Named(k, v) if k == "initial" || k == "terminal" => {
                        matches!(&v.node, Expr::Ident(s) if e.variants.contains(s))
                    }
                    _ => false,
                };
                if !known {
                    out.push(warn(
                        "W0014",
                        format!("`@lifecycle` on enum `{name}` takes only `initial: State` and `terminal: State`, naming its own variants"),
                        &d.span,
                        vec!["repeat an argument to name several: `@lifecycle(initial: Draft, terminal: Done, terminal: Cancelled)`".into()],
                    ));
                }
            }
        }
        let has = |n: &str| anns.iter().any(|a| a.name == n);
        if site == Site::Intent && has("asis") && has("tobe") {
            out.push(Diagnostic {
                level: DiagLevel::Error,
                code: "E0015".into(),
                message: format!("intent `{name}` is marked both `@asis` and `@tobe`"),
                span: d.span.clone(),
                notes: vec![
                    "`@asis` records what existing code does and is skipped by default; `@tobe` is the target and is verified — pick one".into(),
                ],
            });
        }
    }
    out
}

pub(crate) fn duplicate_goal_id(id: &str, span: &Span) -> Diagnostic {
    Diagnostic {
        level: DiagLevel::Error,
        code: "E0014".into(),
        message: format!("duplicate goal id `{id}`: `@id` must be unique across the program"),
        span: span.clone(),
        notes: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(src: &str, extra: &[&str]) -> Vec<String> {
        let prog = intent_lang_syntax::parse(src).unwrap();
        let extra: Vec<String> = extra.iter().map(|s| s.to_string()).collect();
        check_annotations(&prog.declarations, &extra)
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn concept_on_type_is_kept_and_clean() {
        let prog =
            intent_lang_syntax::parse("@concept(\"catalog.Product\")\ntype Product { id: Int }")
                .unwrap();
        let Declaration::Type(t) = &prog.declarations[0].node else {
            panic!()
        };
        assert_eq!(
            concept_of(&t.annotations).as_deref(),
            Some("catalog.Product")
        );
        assert!(check_annotations(&prog.declarations, &[]).is_empty());
    }

    #[test]
    fn misspelled_tobe_is_reported() {
        assert_eq!(
            codes("@tobee intent X(a: Int) { require a > 0 }", &[]),
            vec!["W0013"]
        );
    }

    #[test]
    fn project_annotations_are_allowed() {
        assert!(codes(
            "@owner(\"team-a\") intent X(a: Int) { require a > 0 }",
            &["owner"]
        )
        .is_empty());
    }

    #[test]
    fn goal_ids_are_strings_and_unique() {
        let goal =
            |id: &str, name: &str| format!("@id({id}) goal \"{name}\" {{ realized_by: [X] }}\n");
        assert!(codes(&(goal("\"a\"", "g") + &goal("\"b\"", "h")), &[]).is_empty());
        assert_eq!(
            codes(&(goal("\"a\"", "g") + &goal("\"a\"", "h")), &[]),
            vec!["E0014"]
        );
        assert_eq!(codes(&goal("1", "g"), &[]), vec!["W0014"]);
    }

    #[test]
    fn lifecycle_arguments_name_variants() {
        let e = |args: &str| format!("@lifecycle{args} enum S {{ A, B }}");
        assert!(codes(&e("(initial: A, terminal: B, terminal: A)"), &[]).is_empty());
        for wrong in ["(initial: C)", "(A)", "(start: A)"] {
            assert_eq!(codes(&e(wrong), &[]), vec!["W0014"], "{wrong}");
        }
    }

    #[test]
    fn misplaced_and_conflicting() {
        assert_eq!(
            codes("@lifecycle intent X(a: Int) { require a > 0 }", &[]),
            vec!["W0014"]
        );
        assert_eq!(codes("@concept type T { a: Int }", &[]), vec!["W0014"]);
        assert_eq!(
            codes("@asis @tobe intent X(a: Int) { require a > 0 }", &[]),
            vec!["E0015"]
        );
    }
}
