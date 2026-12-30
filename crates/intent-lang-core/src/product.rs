//! The `product` declaration: what the program is about and the capabilities
//! its goals are grouped under, in the order the author gives them.
//!
//! It is metadata and never reaches the solver. Without one nothing here
//! reports anything: grouping goals is optional.

use std::collections::BTreeSet;

use intent_lang_syntax::ast::*;

use crate::annotations::goal_mark;
use crate::{DiagLevel, Diagnostic};

/// For `--format json` telemetry.
#[derive(Debug, Default, serde::Serialize)]
pub struct ProductSummary {
    /// Name of the program's product, if exactly one is declared.
    pub product: Option<String>,
    /// `<goal>: <capability>` for each reference to an undeclared one.
    pub unknown_capabilities: Vec<String>,
    pub capabilities_without_goal: Vec<String>,
    pub capabilities_with_guardrails_only: Vec<String>,
    pub goals_without_capability: Vec<String>,
}

/// The declaration, unless there is none or more than one.
pub fn the_product<'a>(
    decls: impl Iterator<Item = &'a Spanned<Declaration>>,
) -> Option<(&'a ProductDecl, &'a Span)> {
    let mut found = decls.filter_map(|d| match &d.node {
        Declaration::Product(p) => Some((p, &d.span)),
        _ => None,
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Check the declarations of a program, one slice per file; diagnostics come
/// with the index of their file.
///
/// - `E0016` a second `product`, or a capability declared twice;
/// - `W0015` a goal naming a capability the product does not declare (error
///   under `strict`);
/// - `S0011` a capability no goal names;
/// - `S0012` (info) a capability with guardrails only;
/// - `S0013` (info) a goal without a capability.
///
/// The last three say that something is absent, which one file of several
/// cannot tell; they need `whole_program`.
pub fn check_product(
    files: &[&[Spanned<Declaration>]],
    whole_program: bool,
    strict: bool,
) -> (Vec<(usize, Diagnostic)>, ProductSummary) {
    let mut out = Vec::new();
    let mut summary = ProductSummary::default();
    let mut report = |file: usize, level, code: &str, message: String, span: &Span, notes| {
        let diagnostic = Diagnostic {
            level,
            code: code.to_string(),
            message,
            span: span.clone(),
            notes,
        };
        out.push((file, diagnostic));
    };
    let decls = || {
        files
            .iter()
            .enumerate()
            .flat_map(|(i, ds)| ds.iter().map(move |d| (i, d)))
    };

    let mut products = decls().filter_map(|(i, d)| match &d.node {
        Declaration::Product(p) => Some((i, p, &d.span)),
        _ => None,
    });
    let Some((product_file, product, _)) = products.next() else {
        return (out, summary);
    };
    let mut several = false;
    for (file, p, span) in products {
        several = true;
        report(
            file,
            DiagLevel::Error,
            "E0016",
            format!(
                "second product declaration `{}`: a program has at most one",
                p.name
            ),
            span,
            vec![format!("the first one is `{}`", product.name)],
        );
    }
    if several {
        return (out, summary);
    }
    summary.product = Some(product.name.clone());

    let mut declared: BTreeSet<&str> = BTreeSet::new();
    for c in &product.capabilities {
        if !declared.insert(&c.node.name) {
            report(
                product_file,
                DiagLevel::Error,
                "E0016",
                format!("capability `{}` is declared twice", c.node.name),
                &c.span,
                Vec::new(),
            );
        }
    }
    if declared.is_empty() {
        return (out, summary);
    }

    let mut capable: BTreeSet<String> = BTreeSet::new();
    let mut guarded: BTreeSet<String> = BTreeSet::new();
    for (file, d) in decls() {
        let Declaration::Goal(g) = &d.node else {
            continue;
        };
        let mark = goal_mark(g);
        let kind = mark.as_ref().map(|m| m.kind.clone());
        let Some(group) = mark.and_then(|m| m.group) else {
            if whole_program {
                summary.goals_without_capability.push(g.name.clone());
                report(
                    file,
                    DiagLevel::Info,
                    "S0013",
                    format!("goal `{}` belongs to no capability", g.name),
                    &d.span,
                    vec!["add `@capability(\"…\")` or `@guardrail(\"…\")` to group it".to_string()],
                );
            }
            continue;
        };
        if !declared.contains(group.as_str()) {
            summary
                .unknown_capabilities
                .push(format!("{}: {group}", g.name));
            let mut notes = Vec::new();
            if let Some(c) = closest(&group, &declared) {
                notes.push(format!("did you mean `{c}`?"));
            }
            let names: Vec<&str> = declared.iter().copied().collect();
            notes.push(format!("declared capabilities: {}", names.join(", ")));
            report(
                file,
                if strict {
                    DiagLevel::Error
                } else {
                    DiagLevel::Warning
                },
                "W0015",
                format!(
                    "goal `{}` names capability `{group}`, which product `{}` does not declare",
                    g.name, product.name
                ),
                &d.span,
                notes,
            );
        } else if kind.as_deref() == Some("guardrail") {
            guarded.insert(group);
        } else {
            capable.insert(group);
        }
    }

    let mut reported = BTreeSet::new();
    for c in product.capabilities.iter().filter(|_| whole_program) {
        let name = &c.node.name;
        if capable.contains(name) || !reported.insert(name) {
            continue;
        }
        let (level, code, message) = if guarded.contains(name) {
            summary.capabilities_with_guardrails_only.push(name.clone());
            let m = format!("capability `{name}` has guardrails but no goal it provides");
            (DiagLevel::Info, "S0012", m)
        } else {
            summary.capabilities_without_goal.push(name.clone());
            let m = format!("no goal belongs to capability `{name}`");
            (DiagLevel::Warning, "S0011", m)
        };
        report(product_file, level, code, message, &c.span, Vec::new());
    }
    (out, summary)
}

/// The declared name closest to `name`, if at most half of it differs.
fn closest<'a>(name: &str, declared: &BTreeSet<&'a str>) -> Option<&'a str> {
    declared
        .iter()
        .map(|d| (edit_distance(name, d), *d))
        .min()
        .filter(|(distance, d)| distance * 2 <= d.chars().count().max(name.chars().count()))
        .map(|(_, d)| d)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let substituted = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = substituted.min(diagonal + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use DiagLevel::*;

    const PRODUCT: &str = "product \"售后工单\" {\n\
        summary: \"客户自己提交，客服按时处理\"\n\
        capability \"自助售后\": \"客户从提交到关单\"\n\
        capability \"流转协作\"\n}\n";

    fn check(files: &[String], whole: bool, strict: bool) -> Vec<(usize, String, DiagLevel)> {
        let parsed: Vec<Program> = files
            .iter()
            .map(|s| intent_lang_syntax::parse(s).unwrap())
            .collect();
        let slices: Vec<&[Spanned<Declaration>]> =
            parsed.iter().map(|p| p.declarations.as_slice()).collect();
        check_product(&slices, whole, strict)
            .0
            .into_iter()
            .map(|(f, d)| (f, d.code, d.level))
            .collect()
    }

    fn goal(annotation: &str, name: &str) -> String {
        format!("{annotation} goal \"{name}\" {{ realized_by: [X] }}\n")
    }

    #[test]
    fn findings_over_a_program() {
        let clean = [
            goal("@guardrail(\"流转协作\")", "c") + &goal("@capability(\"流转协作\")", "b"),
            PRODUCT.to_string(),
            goal("@capability(\"自助售后\")", "a"),
        ];
        let typo = goal("@capability(\"自助售货\")", "typo");
        let with = |extra: &str| {
            let mut files = clean.to_vec();
            files.push(extra.to_string());
            files
        };
        let f = |file, code: &str, level| vec![(file, code.to_string(), level)];
        let cases = [
            ("clean", clean.to_vec(), true, true, vec![]),
            ("no product", vec![goal("", "a")], true, true, vec![]),
            (
                "product without capabilities",
                vec![
                    "product \"计费\" {}".to_string(),
                    goal("@capability(\"x\")", "a"),
                ],
                true,
                true,
                vec![],
            ),
            ("typo", with(&typo), true, false, f(3, "W0015", Warning)),
            (
                "typo, strict",
                with(&typo),
                true,
                true,
                f(3, "W0015", Error),
            ),
            (
                "second product",
                with("product \"b\" {}"),
                true,
                false,
                f(3, "E0016", Error),
            ),
            (
                "capability twice",
                vec!["product \"p\" { capability \"a\" capability \"a\" }".to_string()],
                false,
                false,
                f(0, "E0016", Error),
            ),
            (
                "no group",
                with(&goal("", "x")),
                true,
                true,
                f(3, "S0013", Info),
            ),
            (
                "empty and guardrail-only capabilities",
                vec![PRODUCT.to_string() + &goal("@guardrail(\"流转协作\")", "g")],
                true,
                true,
                vec![(0, "S0011".into(), Warning), (0, "S0012".into(), Info)],
            ),
            (
                "one file cannot tell what others hold",
                vec![PRODUCT.to_string() + &goal("", "x")],
                false,
                true,
                vec![],
            ),
            (
                "one file can tell a wrong name",
                vec![PRODUCT.to_string() + &typo],
                false,
                false,
                f(0, "W0015", Warning),
            ),
        ];
        for (what, files, whole, strict, expected) in cases {
            assert_eq!(check(&files, whole, strict), expected, "{what}");
        }
    }

    #[test]
    fn a_wrong_name_gets_the_closest_as_a_hint() {
        let src = PRODUCT.to_string() + &goal("@capability(\"自助售货\")", "typo");
        let prog = intent_lang_syntax::parse(&src).unwrap();
        let (diags, _) = check_product(&[&prog.declarations], false, false);
        assert_eq!(diags[0].1.notes[0], "did you mean `自助售后`?");
    }
}
