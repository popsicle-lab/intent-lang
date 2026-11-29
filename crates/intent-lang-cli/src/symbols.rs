//! `intent symbols <file|dir>` — the `intent.symbols` artifact.
//!
//! The declarations of each file as written, with imported types resolved
//! to the file that declares them. Downstream tools (workflow engines,
//! ontology checkers, editors) read this instead of linking the parser.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value};

use intent_lang_core::analysis::{clause_index, expr_to_text, intent_lifecycle, Lifecycle};
use intent_lang_core::annotations::concept_of;
use intent_lang_core::program::{discover, resolve_file, Loader, ResolvedFile, SymbolKind};
use intent_lang_syntax::ast::*;

#[derive(Serialize)]
pub struct FileSymbols {
    pub file: String,
    pub imports: Vec<Value>,
    pub types: Vec<Value>,
    pub enums: Vec<Value>,
    pub functions: Vec<Value>,
    pub intents: Vec<Value>,
    pub safeties: Vec<Value>,
    pub goals: Vec<Value>,
    pub examples: Vec<Value>,
    /// Resolution errors (E0010–E0014); symbols are still listed.
    pub errors: Vec<String>,
}

fn arg_value(e: &Spanned<Expr>) -> Value {
    match &e.node {
        Expr::StringLit(s) => json!(s),
        Expr::IntLit(n) => json!(n),
        Expr::BoolLit(b) => json!(b),
        Expr::Ident(n) => json!(n),
        _ => json!(expr_to_text(e)),
    }
}

pub fn annotations_json(anns: &[Annotation]) -> Vec<Value> {
    anns.iter()
        .map(|a| {
            let args: Vec<Value> = a
                .args
                .iter()
                .map(|arg| match arg {
                    AnnotationArg::Positional(e) => arg_value(e),
                    AnnotationArg::Named(k, e) => json!({ k: arg_value(e) }),
                })
                .collect();
            json!({ "name": a.name, "args": args })
        })
        .collect()
}

fn lifecycle_str(l: Lifecycle) -> &'static str {
    match l {
        Lifecycle::AsIs => "asis",
        Lifecycle::ToBe => "tobe",
        Lifecycle::Current => "current",
    }
}

struct Resolver<'a> {
    r: &'a ResolvedFile,
    /// canonical → (file, declared name) for imported symbols
    foreign: HashMap<&'a str, (String, &'a str)>,
}

impl Resolver<'_> {
    /// `{type, declared_in}`: the type as written, and where its named
    /// part is declared (null for builtins and unknown names).
    fn typed(&self, written: &TypeExpr, canonical: &TypeExpr) -> Value {
        let head = |t: &TypeExpr| match t {
            TypeExpr::Named(n) | TypeExpr::Generic(n, _) => n.clone(),
            TypeExpr::Qualified(m, n) => format!("{m}.{n}"),
        };
        let inner = match canonical {
            TypeExpr::Generic(_, args) if !args.is_empty() => &args[0],
            t => t,
        };
        let c = head(inner);
        let declared_in = if let Some((file, name)) = self.foreign.get(c.as_str()) {
            json!({ "file": file, "name": name })
        } else if self.r.own_decls().iter().any(|d| match &d.node {
            Declaration::Type(t) => t.name == c,
            Declaration::Enum(e) => e.name == c,
            _ => false,
        }) {
            json!({ "file": crate::display(&self.r.path), "name": c })
        } else {
            Value::Null
        };
        json!({ "type": written.to_string(), "declared_in": declared_in })
    }

    fn params(&self, written: &[Param], canonical: &[Param]) -> Vec<Value> {
        written
            .iter()
            .zip(canonical)
            .map(|(w, c)| {
                let mut v = self.typed(&w.ty, &c.ty);
                v["name"] = json!(w.name);
                v
            })
            .collect()
    }
}

pub fn file_symbols(r: &ResolvedFile) -> FileSymbols {
    let res = Resolver {
        r,
        foreign: r
            .foreign
            .iter()
            .filter(|f| f.kind != SymbolKind::Function)
            .map(|f| {
                (
                    f.canonical.as_str(),
                    (crate::display(&f.module), f.name.as_str()),
                )
            })
            .collect(),
    };
    // Own declarations as written, paired with their resolved form.
    let written: Vec<&Spanned<Declaration>> = r
        .ast
        .declarations
        .iter()
        .filter(|d| !matches!(d.node, Declaration::Import(_)))
        .collect();
    let canonical = r.own_decls();
    let clauses = clause_index(&r.program);
    let example_count = |intent: &str| {
        r.ast
            .declarations
            .iter()
            .filter(|d| matches!(&d.node, Declaration::Example(e) if e.intent == intent))
            .count()
    };

    let mut out = FileSymbols {
        file: crate::display(&r.path),
        imports: r
            .imports
            .iter()
            .map(|i| {
                json!({
                    "path": i.path,
                    "alias": i.alias,
                    "resolved": i.resolved.as_deref().map(crate::display),
                })
            })
            .collect(),
        types: vec![],
        enums: vec![],
        functions: vec![],
        intents: vec![],
        safeties: vec![],
        goals: vec![],
        examples: vec![],
        errors: r
            .diagnostics
            .iter()
            .filter(|d| d.level == intent_lang_core::DiagLevel::Error)
            .map(|d| format!("{}: {}", d.code, d.message))
            .collect(),
    };

    let key = |d: &Declaration| -> Option<(u8, String)> {
        Some(match d {
            Declaration::Type(t) => (0, t.name.clone()),
            Declaration::Enum(e) => (0, e.name.clone()),
            Declaration::Function(f) => (1, f.name.clone()),
            Declaration::Intent(i) => (2, i.name.clone()),
            Declaration::Safety(s) => (3, s.name.clone()),
            _ => return None,
        })
    };
    let by_key: HashMap<(u8, String), &Declaration> = canonical
        .iter()
        .filter_map(|d| key(&d.node).map(|k| (k, &d.node)))
        .collect();
    for w in &written {
        let c = key(&w.node)
            .and_then(|k| by_key.get(&k).copied())
            .unwrap_or(&w.node);
        match (&w.node, c) {
            (Declaration::Type(t), Declaration::Type(ct)) => out.types.push(json!({
                "name": t.name,
                "annotations": annotations_json(&t.annotations),
                "concept": concept_of(&t.annotations),
                "fields": t.fields.iter().zip(&ct.fields).map(|(f, cf)| {
                    let mut v = res.typed(&f.ty, &cf.ty);
                    v["name"] = json!(f.name);
                    v
                }).collect::<Vec<_>>(),
            })),
            (Declaration::Enum(e), _) => out.enums.push(json!({
                "name": e.name,
                "annotations": annotations_json(&e.annotations),
                "concept": concept_of(&e.annotations),
                "lifecycle": e.is_lifecycle(),
                "variants": e.variants,
            })),
            (Declaration::Function(f), Declaration::Function(cf)) => out.functions.push(json!({
                "name": f.name,
                "annotations": annotations_json(&f.annotations),
                "params": res.params(&f.params, &cf.params),
                "returns": res.typed(&f.return_type, &cf.return_type),
            })),
            (Declaration::Intent(i), Declaration::Intent(ci)) => {
                let modifies = match &i.modifies {
                    None => Value::Null,
                    Some(ModifiesSpec::Wildcard) => json!("*"),
                    Some(ModifiesSpec::Paths(ps)) => {
                        json!(ps.iter().map(expr_to_text).collect::<Vec<_>>())
                    }
                };
                out.intents.push(json!({
                    "name": i.name,
                    "lifecycle": lifecycle_str(intent_lifecycle(i)),
                    "annotations": annotations_json(&i.annotations),
                    "params": res.params(&i.params, &ci.params),
                    "modifies": modifies,
                    "clauses": clauses.iter().filter(|c| c.owner == i.name).map(|c| json!({
                        "id": c.id,
                        "kind": c.kind,
                        "label": c.label,
                        "else_reject": c.else_reject,
                        "executability": c.executability,
                        "text": c.text,
                    })).collect::<Vec<_>>(),
                    "examples": example_count(&i.name),
                }));
            }
            (Declaration::Safety(s), Declaration::Safety(cs)) => out.safeties.push(json!({
                "name": s.name,
                "annotations": annotations_json(&s.annotations),
                "params": res.params(&s.params, &cs.params),
                "invariants": clauses.iter().filter(|c| c.owner == s.name).map(|c| json!({
                    "id": c.id, "text": c.text,
                })).collect::<Vec<_>>(),
            })),
            (Declaration::Goal(g), _) => {
                let kind = g
                    .annotations
                    .iter()
                    .find(|a| a.name == "capability" || a.name == "guardrail");
                out.goals.push(json!({
                    "name": g.name,
                    "annotations": annotations_json(&g.annotations),
                    "kind": kind.map(|a| a.name.clone()),
                    "stakeholder": g.stakeholder,
                    "realized_by": g.realized_by,
                }));
            }
            (Declaration::Example(e), _) => out.examples.push(json!({
                "intent": e.intent,
                "title": e.title,
            })),
            _ => {}
        }
    }
    out
}

/// Symbols of a file or of every file under a directory.
pub fn collect(path: &Path) -> Result<(bool, Vec<FileSymbols>), String> {
    let program = path.is_dir();
    let roots = if program {
        discover(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?
    } else {
        vec![path.to_path_buf()]
    };
    let mut loader = Loader::new();
    let mut files = Vec::new();
    for root in roots {
        let r = resolve_file(&mut loader, &root)
            .map_err(|e| format!("{}: {}", root.display(), e.message()))?;
        files.push(file_symbols(&r));
    }
    Ok((program, files))
}
