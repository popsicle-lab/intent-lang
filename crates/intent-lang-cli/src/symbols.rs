//! `intent symbols <file|dir>` — the `intent.symbols` artifact.
//!
//! The declarations of each file as written, with imported types resolved
//! to the file that declares them and `realized_by` names resolved to the
//! declarations they mean. Downstream tools (workflow engines, ontology
//! checkers, editors) read this instead of linking the parser.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value};

use intent_lang_core::analysis::{clause_index, expr_to_text, intent_lifecycle, Lifecycle};
use intent_lang_core::annotations::{concept_of, goal_id, goal_mark};
use intent_lang_core::product::the_product;
use intent_lang_core::program::{
    discover, line_col, resolve_file, Loader, ResolvedFile, SymbolKind,
};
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
    pub theorems: Vec<Value>,
    pub axioms: Vec<Value>,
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

/// Where the program declares each name a goal may list in `realized_by`.
type Realizers = BTreeMap<String, Vec<(&'static str, String, usize)>>;

fn realizers(files: &[ResolvedFile]) -> Realizers {
    let mut out = Realizers::new();
    for f in files {
        for d in f.own_decls() {
            let (kind, name) = match &d.node {
                Declaration::Intent(i) => ("intent", &i.name),
                Declaration::Safety(s) => ("safety", &s.name),
                Declaration::Theorem(t) => ("theorem", &t.name),
                _ => continue,
            };
            let line = line_col(&f.source, d.span.start).0;
            let at = (kind, crate::display(&f.path), line);
            out.entry(name.clone()).or_default().push(at);
        }
    }
    out
}

/// One `realized_by` entry. `declared_in` is empty when the name is unknown
/// here and has several entries when it is ambiguous; `kind` needs exactly
/// one.
fn realizer_json(name: &str, all: &Realizers) -> Value {
    let found = all.get(name).map_or(&[][..], Vec::as_slice);
    json!({
        "name": name,
        "kind": match found {
            [(kind, _, _)] => json!(kind),
            _ => Value::Null,
        },
        "declared_in": found
            .iter()
            .map(|(_, file, line)| json!({ "file": file, "line": line }))
            .collect::<Vec<_>>(),
    })
}

fn bindings_json(bindings: &[ExampleBinding]) -> Vec<Value> {
    bindings
        .iter()
        .map(|b| json!({ "path": expr_to_text(&b.path), "value": arg_value(&b.value) }))
        .collect()
}

fn file_symbols(r: &ResolvedFile, all: &Realizers) -> FileSymbols {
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
        theorems: vec![],
        axioms: vec![],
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
    let line = |span: &Span| line_col(&r.source, span.start).0;
    let written_text = |span: &Span| r.source.get(span.start..span.end).unwrap_or("").trim();
    for w in &written {
        let at = line(&w.span);
        let c = key(&w.node)
            .and_then(|k| by_key.get(&k).copied())
            .unwrap_or(&w.node);
        match (&w.node, c) {
            (Declaration::Type(t), Declaration::Type(ct)) => out.types.push(json!({
                "name": t.name,
                "line": at,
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
                "line": at,
                "annotations": annotations_json(&e.annotations),
                "concept": concept_of(&e.annotations),
                "lifecycle": e.is_lifecycle(),
                "variants": e.variants,
            })),
            (Declaration::Function(f), Declaration::Function(cf)) => out.functions.push(json!({
                "name": f.name,
                "line": at,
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
                    "line": at,
                    "lifecycle": lifecycle_str(intent_lifecycle(i)),
                    "annotations": annotations_json(&i.annotations),
                    "params": res.params(&i.params, &ci.params),
                    "modifies": modifies,
                    "clauses": clauses.iter().filter(|c| c.owner == i.name).zip(&i.clauses).map(|(c, w)| json!({
                        "id": c.id,
                        "line": line(&w.span),
                        "kind": c.kind,
                        "label": c.label,
                        "else_reject": c.else_reject,
                        "executability": c.executability,
                        "text": c.text,
                        "written": written_text(&w.node.expr.span),
                    })).collect::<Vec<_>>(),
                    "examples": example_count(&i.name),
                }));
            }
            (Declaration::Safety(s), Declaration::Safety(cs)) => out.safeties.push(json!({
                "name": s.name,
                "line": at,
                "annotations": annotations_json(&s.annotations),
                "params": res.params(&s.params, &cs.params),
                "invariants": clauses.iter().filter(|c| c.owner == s.name).zip(&s.invariants).map(|(c, w)| json!({
                    "id": c.id,
                    "line": line(&w.span),
                    "text": c.text,
                    "written": written_text(&w.span),
                })).collect::<Vec<_>>(),
            })),
            (Declaration::Theorem(t), _) => out.theorems.push(json!({
                "name": t.name,
                "line": at,
                "annotations": annotations_json(&t.annotations),
                "written": written_text(&t.body.span),
            })),
            (Declaration::Axiom(a), _) => out.axioms.push(json!({
                "name": a.name,
                "line": at,
                "annotations": annotations_json(&a.annotations),
                "written": written_text(&a.body.span),
            })),
            (Declaration::Goal(g), _) => {
                let mark = goal_mark(g);
                out.goals.push(json!({
                    "id": goal_id(g),
                    "name": g.name,
                    "line": at,
                    "annotations": annotations_json(&g.annotations),
                    "kind": mark.as_ref().map(|m| m.kind.clone()),
                    "group": mark.and_then(|m| m.group),
                    "rationale": g.rationale,
                    "measure": g.measure,
                    "stakeholder": g.stakeholder,
                    "realized_by": g.realized_by,
                    "realizers": g.realized_by.iter().map(|n| realizer_json(n, all)).collect::<Vec<_>>(),
                }));
            }
            (Declaration::Example(e), _) => out.examples.push(json!({
                "intent": e.intent,
                "title": e.title,
                "line": at,
                "given": bindings_json(&e.given),
                "expect": bindings_json(&e.expect),
            })),
            _ => {}
        }
    }
    out
}

pub struct Symbols {
    pub program: bool,
    /// Null without a `product` declaration, and with more than one (then
    /// `intent check` reports `E0016`).
    pub product: Value,
    pub lifecycles: Vec<intent_lang_core::lifecycle::Machine>,
    pub files: Vec<FileSymbols>,
}

fn product_json(files: &[ResolvedFile]) -> Value {
    let all = files.iter().flat_map(ResolvedFile::own_decls);
    let Some((p, span)) = the_product(all) else {
        return Value::Null;
    };
    let file = files
        .iter()
        .find(|f| f.own_decls().iter().any(|d| std::ptr::eq(&d.span, span)))
        .expect("the declaration comes from one of the files");
    let line = |s: &Span| line_col(&file.source, s.start).0;
    json!({
        "name": p.name,
        "summary": p.summary,
        "file": crate::display(&file.path),
        "line": line(span),
        "annotations": annotations_json(&p.annotations),
        "capabilities": p.capabilities.iter().map(|c| json!({
            "name": c.node.name,
            "description": c.node.description,
            "line": line(&c.span),
        })).collect::<Vec<_>>(),
    })
}

/// Symbols of a file or of every file under a directory.
pub fn collect(path: &Path) -> Result<Symbols, String> {
    let program = path.is_dir();
    let roots = if program {
        discover(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?
    } else {
        vec![path.to_path_buf()]
    };
    let mut loader = Loader::new();
    let mut resolved = Vec::new();
    for root in roots {
        let r = resolve_file(&mut loader, &root)
            .map_err(|e| format!("{}: {}", root.display(), e.message()))?;
        resolved.push(r);
    }
    let all = realizers(&resolved);
    Ok(Symbols {
        program,
        product: product_json(&resolved),
        lifecycles: intent_lang_core::lifecycle::machines(&resolved),
        files: resolved.iter().map(|r| file_symbols(r, &all)).collect(),
    })
}
