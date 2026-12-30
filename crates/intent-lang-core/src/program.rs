//! Multi-file programs: file `import` loading and whole-directory checking.
//!
//! # Model
//!
//! - **A file is a scope.** `import "<path>" [as alias]` brings the imported
//!   file's `type`, `enum` and `function` declarations into the importing
//!   file. `intent`, `goal`, `example`, `safety`, `theorem` and `axiom` are
//!   never imported: rules stay with the file that states them, so a `safety`
//!   only governs the intents written next to it.
//! - **A directory is a program.** Every `.intent` file under it is checked as
//!   its own scope; the program adds the cross-file facts no single file can
//!   see — goal claims (`realized_by`), duplicate rule names, lifecycles whose
//!   transitions are spread over several files.
//!
//! # Resolution
//!
//! Checking a file produces a *flattened* [`Program`]: the declarations it
//! imports (transitively, dependencies first) followed by its own. Every
//! name in it is canonical, so the rest of the pipeline (type checker, VC
//! generator, SMT encoder, structure checks, acceptance codegen) works on a
//! single program exactly as before.
//!
//! - An imported symbol keeps its own name unless that name is taken —
//!   by a declaration of the importing file or by another imported module.
//!   Then it is renamed `<module>__<Name>` and must be written qualified
//!   (`alias.Name`) in source.
//! - Enum variants are bare identifiers. A variant name shared by two enums
//!   of the flattened program is renamed `<Enum>__<Variant>`; a bare use is
//!   resolved through the type on the other side of `==` / `!=`, the declared
//!   type of an `example` path or a function parameter. When no context
//!   decides, it is an error (E0013) and `alias.Variant` or `Enum.Variant`
//!   disambiguates.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use intent_lang_syntax::ast::*;

use crate::{DiagLevel, Diagnostic};

// ── Loading ─────────────────────────────────────────────────────

/// One parsed source file.
#[derive(Debug)]
pub struct ParsedFile {
    /// Path as reached (root path as given; imports joined lexically).
    pub path: PathBuf,
    pub source: String,
    pub ast: Program,
}

#[derive(Debug, Clone)]
pub enum LoadError {
    Io(String),
    Parse { message: String, span: Span },
}

impl LoadError {
    pub fn message(&self) -> String {
        match self {
            LoadError::Io(m) => m.clone(),
            LoadError::Parse { message, .. } => message.clone(),
        }
    }
}

/// Parses each file at most once across a whole program.
#[derive(Default)]
pub struct Loader {
    cache: HashMap<PathBuf, Result<Rc<ParsedFile>, LoadError>>,
}

impl Loader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load(&mut self, path: &Path) -> Result<Rc<ParsedFile>, LoadError> {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| normalize(path));
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        let loaded = match std::fs::read_to_string(path) {
            Err(e) => Err(LoadError::Io(format!(
                "cannot read {}: {e}",
                path.display()
            ))),
            Ok(source) => match intent_lang_syntax::parse(&source) {
                Err(e) => Err(LoadError::Parse {
                    message: e.message,
                    span: e.span,
                }),
                Ok(ast) => Ok(Rc::new(ParsedFile {
                    path: normalize(path),
                    source,
                    ast,
                })),
            },
        };
        self.cache.insert(key, loaded.clone());
        loaded
    }

    /// Register in-memory source (tests, editors) under `path`.
    pub fn insert_source(&mut self, path: &Path, source: &str) -> Result<(), LoadError> {
        let ast = intent_lang_syntax::parse(source).map_err(|e| LoadError::Parse {
            message: e.message,
            span: e.span,
        })?;
        self.cache.insert(
            normalize(path),
            Ok(Rc::new(ParsedFile {
                path: normalize(path),
                source: source.to_string(),
                ast,
            })),
        );
        Ok(())
    }

    fn key_of(&self, path: &Path) -> PathBuf {
        if self.cache.contains_key(&normalize(path)) {
            return normalize(path);
        }
        std::fs::canonicalize(path).unwrap_or_else(|_| normalize(path))
    }
}

/// Lexical path normalization (`a/./b/../c` → `a/c`), no filesystem access.
pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

// ── Resolved file ───────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct ResolvedImport {
    /// Path as written in the import.
    pub path: String,
    pub alias: String,
    /// Where it resolved to (None: could not be loaded).
    pub resolved: Option<PathBuf>,
    pub span: Span,
}

/// Where an enum of the flattened program comes from. Used to merge the
/// lifecycle of one enum across every file that references it.
#[derive(Debug, Clone)]
pub struct EnumOrigin {
    /// Name in the flattened program.
    pub canonical: String,
    /// Defining file.
    pub module: PathBuf,
    /// Name as declared.
    pub name: String,
    /// `(declared variant, canonical variant)` in declaration order.
    pub variants: Vec<(String, String)>,
    pub lifecycle: bool,
    pub imported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolKind {
    Type,
    Enum,
    Function,
}

/// An imported declaration of the flattened program.
#[derive(Debug, Clone)]
pub struct ForeignSymbol {
    pub canonical: String,
    pub module: PathBuf,
    pub name: String,
    pub kind: SymbolKind,
}

#[derive(Debug)]
pub struct ResolvedFile {
    pub path: PathBuf,
    pub source: String,
    /// The file as written.
    pub ast: Program,
    /// Imported declarations first, then the file's own; imports removed,
    /// every name canonical.
    pub program: Program,
    /// How many leading declarations of `program` are imported.
    pub imported_decls: usize,
    pub imports: Vec<ResolvedImport>,
    pub foreign: Vec<ForeignSymbol>,
    pub enums: Vec<EnumOrigin>,
    /// Resolution diagnostics; spans are in this file.
    pub diagnostics: Vec<Diagnostic>,
}

impl ResolvedFile {
    /// The file's own declarations within the flattened program.
    pub fn own_decls(&self) -> &[Spanned<Declaration>] {
        &self.program.declarations[self.imported_decls..]
    }
}

fn diag(
    level: DiagLevel,
    code: &str,
    message: String,
    span: &Span,
    notes: Vec<String>,
) -> Diagnostic {
    Diagnostic {
        level,
        code: code.to_string(),
        message,
        span: span.clone(),
        notes,
    }
}

fn error(code: &str, message: String, span: &Span) -> Diagnostic {
    diag(DiagLevel::Error, code, message, span, Vec::new())
}

// ── Module graph ────────────────────────────────────────────────

struct Module {
    file: Rc<ParsedFile>,
    /// (alias, target module index, span) for every loadable file import.
    imports: Vec<(String, usize, Span)>,
}

struct Graph {
    modules: Vec<Module>,
    /// Dependencies first; excludes the root (index 0).
    order: Vec<usize>,
    root_imports: Vec<ResolvedImport>,
    diagnostics: Vec<Diagnostic>,
}

fn import_alias(i: &ImportDecl) -> String {
    i.alias.clone().unwrap_or_else(|| match &i.path {
        ImportPath::File(p) => Path::new(p)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string(),
        ImportPath::Plugin(segs) => segs.last().cloned().unwrap_or_default(),
    })
}

fn build_graph(loader: &mut Loader, root: Rc<ParsedFile>) -> Graph {
    let mut g = Graph {
        modules: vec![Module {
            file: root,
            imports: Vec::new(),
        }],
        order: Vec::new(),
        root_imports: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut index: HashMap<PathBuf, usize> = HashMap::new();
    let root_key = loader.key_of(&g.modules[0].file.path);
    index.insert(root_key, 0);

    // Iterative DFS with an explicit stack: (module, next import position).
    // `via` is the root import span a failure is reported at.
    let mut state: HashMap<usize, u8> = HashMap::new(); // 1 = on stack, 2 = done
    let mut stack: Vec<(usize, usize, Option<Span>)> = vec![(0, 0, None)];
    state.insert(0, 1);

    while let Some(&mut (m, ref mut pos, ref via)) = stack.last_mut() {
        let via = via.clone();
        let decls: Vec<(ImportDecl, Span)> = g.modules[m]
            .file
            .ast
            .declarations
            .iter()
            .filter_map(|d| match &d.node {
                Declaration::Import(i) => Some((i.clone(), d.span.clone())),
                _ => None,
            })
            .collect();
        if *pos >= decls.len() {
            stack.pop();
            state.insert(m, 2);
            if m != 0 {
                g.order.push(m);
            }
            continue;
        }
        let (imp, span) = decls[*pos].clone();
        *pos += 1;

        let ImportPath::File(rel) = &imp.path else {
            continue; // plugin imports are resolved by the plugin system
        };
        let alias = import_alias(&imp);
        let report_span = via.clone().unwrap_or_else(|| span.clone());
        let base = g.modules[m]
            .file
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let target_path = normalize(&base.join(rel));
        let chain = if m == 0 {
            String::new()
        } else {
            format!(" (imported by {})", g.modules[m].file.path.display())
        };

        let loaded = loader.load(&target_path);
        let target = match loaded {
            Err(e) => {
                let detail = match &e {
                    LoadError::Io(msg) => msg.clone(),
                    LoadError::Parse { message, .. } => {
                        format!("parse error in {}: {message}", target_path.display())
                    }
                };
                g.diagnostics.push(error(
                    "E0010",
                    format!("cannot load import `{rel}`{chain}: {detail}"),
                    &report_span,
                ));
                if m == 0 {
                    g.root_imports.push(ResolvedImport {
                        path: rel.clone(),
                        alias,
                        resolved: None,
                        span,
                    });
                }
                continue;
            }
            Ok(f) => f,
        };
        let key = loader.key_of(&target_path);
        let t = match index.get(&key) {
            Some(&t) => t,
            None => {
                let t = g.modules.len();
                g.modules.push(Module {
                    file: target,
                    imports: Vec::new(),
                });
                index.insert(key, t);
                t
            }
        };
        if m == 0 {
            g.root_imports.push(ResolvedImport {
                path: rel.clone(),
                alias: alias.clone(),
                resolved: Some(g.modules[t].file.path.clone()),
                span: span.clone(),
            });
        }
        match state.get(&t) {
            Some(1) => {
                g.diagnostics.push(error(
                    "E0011",
                    format!(
                        "import cycle: {} imports {}, which is already being imported",
                        g.modules[m].file.path.display(),
                        g.modules[t].file.path.display()
                    ),
                    &report_span,
                ));
                continue;
            }
            Some(_) => {}
            None => {
                state.insert(t, 1);
                stack.push((t, 0, Some(report_span)));
            }
        }
        g.modules[m].imports.push((alias, t, span));
    }
    g
}

// ── Scopes ──────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq)]
enum Res {
    One(String),
    /// Same name from several imported modules.
    Ambiguous(Vec<String>),
}

#[derive(Default)]
struct Scope {
    /// type/enum namespace: written name → canonical
    types: HashMap<String, Res>,
    functions: HashMap<String, Res>,
    /// alias → module index
    aliases: HashMap<String, usize>,
    /// canonical names of the enums visible here
    enums: BTreeSet<String>,
}

struct Exports {
    /// declared name → (canonical, kind)
    types: BTreeMap<String, (String, SymbolKind)>,
    functions: BTreeMap<String, String>,
}

fn sanitize(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.chars().next().is_none_or(|c| c.is_ascii_digit()) {
        out.insert(0, 'm');
    }
    out
}

/// Resolve one file and its imports into a flattened program.
pub fn resolve_file(loader: &mut Loader, path: &Path) -> Result<ResolvedFile, LoadError> {
    let root = loader.load(path)?;
    Ok(resolve(loader, root))
}

fn resolve(loader: &mut Loader, root: Rc<ParsedFile>) -> ResolvedFile {
    let g = build_graph(loader, root);
    let mut diags = g.diagnostics.clone();
    let n = g.modules.len();

    // Module prefixes for renamed symbols, unique per program.
    let mut prefixes: Vec<String> = Vec::with_capacity(n);
    let mut used: BTreeSet<String> = BTreeSet::new();
    for m in &g.modules {
        let stem = m
            .file
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("module");
        let mut p = sanitize(stem);
        let mut k = 2;
        while !used.insert(p.clone()) {
            p = format!("{}_{k}", sanitize(stem));
            k += 1;
        }
        prefixes.push(p);
    }

    // Declared names per module (first declaration wins; duplicates → E0014).
    let mut declared_types: Vec<BTreeMap<String, SymbolKind>> = vec![BTreeMap::new(); n];
    let mut declared_fns: Vec<BTreeSet<String>> = vec![BTreeSet::new(); n];
    for (mi, m) in g.modules.iter().enumerate() {
        let mut first: HashMap<(bool, String), Span> = HashMap::new();
        for d in &m.file.ast.declarations {
            let (name, kind) = match &d.node {
                Declaration::Type(t) => (&t.name, SymbolKind::Type),
                Declaration::Enum(e) => (&e.name, SymbolKind::Enum),
                Declaration::Function(f) => (&f.name, SymbolKind::Function),
                _ => continue,
            };
            let ns_fn = kind == SymbolKind::Function;
            if let Some(prev) = first.get(&(ns_fn, name.clone())) {
                if mi == 0 {
                    let (line, _) = line_col(&m.file.source, prev.start);
                    diags.push(diag(
                        DiagLevel::Error,
                        "E0014",
                        format!("duplicate declaration `{name}` in this file"),
                        &d.span,
                        vec![format!("first declared at line {line}")],
                    ));
                }
                continue;
            }
            first.insert((ns_fn, name.clone()), d.span.clone());
            if ns_fn {
                declared_fns[mi].insert(name.clone());
            } else {
                declared_types[mi].insert(name.clone(), kind);
            }
        }
    }

    // Canonical names: an imported symbol keeps its name unless the root
    // declares it or another module exports it too.
    let mut type_owners: HashMap<&str, usize> = HashMap::new();
    let mut fn_owners: HashMap<&str, usize> = HashMap::new();
    for (mi, ts) in declared_types.iter().enumerate() {
        for name in ts.keys() {
            *type_owners.entry(name.as_str()).or_insert(0) += 1;
        }
        let _ = mi;
    }
    for fs in &declared_fns {
        for name in fs {
            *fn_owners.entry(name.as_str()).or_insert(0) += 1;
        }
    }
    let exports: Vec<Exports> = (0..n)
        .map(|mi| Exports {
            types: declared_types[mi]
                .iter()
                .map(|(name, kind)| {
                    let canonical = if mi == 0 || type_owners[name.as_str()] == 1 {
                        name.clone()
                    } else {
                        format!("{}__{name}", prefixes[mi])
                    };
                    (name.clone(), (canonical, *kind))
                })
                .collect(),
            functions: declared_fns[mi]
                .iter()
                .map(|name| {
                    let canonical = if mi == 0 || fn_owners[name.as_str()] == 1 {
                        name.clone()
                    } else {
                        format!("{}__{name}", prefixes[mi])
                    };
                    (name.clone(), canonical)
                })
                .collect(),
        })
        .collect();

    // Enum variants: canonical enum → declared variants; a variant name
    // shared by two enums of the flattened program is renamed.
    let mut enum_variants: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut enum_decl: BTreeMap<String, (usize, String, bool)> = BTreeMap::new();
    for (mi, m) in g.modules.iter().enumerate() {
        for d in &m.file.ast.declarations {
            if let Declaration::Enum(e) = &d.node {
                let Some((canonical, SymbolKind::Enum)) = exports[mi].types.get(&e.name) else {
                    continue;
                };
                if enum_variants.contains_key(canonical) {
                    continue;
                }
                enum_variants.insert(canonical.clone(), e.variants.clone());
                enum_decl.insert(canonical.clone(), (mi, e.name.clone(), e.is_lifecycle()));
            }
        }
    }
    let mut variant_count: HashMap<&str, usize> = HashMap::new();
    for vs in enum_variants.values() {
        for v in vs.iter().collect::<BTreeSet<_>>() {
            *variant_count.entry(v.as_str()).or_insert(0) += 1;
        }
    }
    let canonical_variant = |enum_canonical: &str, v: &str| -> String {
        if variant_count.get(v).copied().unwrap_or(0) > 1 {
            format!("{enum_canonical}__{v}")
        } else {
            v.to_string()
        }
    };
    let variant_map: BTreeMap<String, Vec<(String, String)>> = enum_variants
        .iter()
        .map(|(e, vs)| {
            (
                e.clone(),
                vs.iter()
                    .map(|v| (v.clone(), canonical_variant(e, v)))
                    .collect(),
            )
        })
        .collect();

    // Scopes.
    let scopes: Vec<Scope> = (0..n)
        .map(|mi| {
            let mut s = Scope::default();
            for (name, (canonical, kind)) in &exports[mi].types {
                s.types.insert(name.clone(), Res::One(canonical.clone()));
                if *kind == SymbolKind::Enum {
                    s.enums.insert(canonical.clone());
                }
            }
            for (name, canonical) in &exports[mi].functions {
                s.functions.insert(name.clone(), Res::One(canonical.clone()));
            }
            for (alias, t, span) in &g.modules[mi].imports {
                if let Some(&prev) = s.aliases.get(alias) {
                    if prev != *t && mi == 0 {
                        diags.push(error(
                            "E0013",
                            format!("import alias `{alias}` is used for two different files; rename one with `as`"),
                            span,
                        ));
                    }
                    continue;
                }
                s.aliases.insert(alias.clone(), *t);
                for (name, (canonical, kind)) in &exports[*t].types {
                    if *kind == SymbolKind::Enum {
                        s.enums.insert(canonical.clone());
                    }
                    if exports[mi].types.contains_key(name) {
                        continue; // shadowed by a local declaration
                    }
                    merge_res(&mut s.types, name, canonical);
                }
                for (name, canonical) in &exports[*t].functions {
                    if exports[mi].functions.contains_key(name) {
                        continue;
                    }
                    merge_res(&mut s.functions, name, canonical);
                }
            }
            s
        })
        .collect();

    // Pass 1: rewrite type expressions everywhere, collect struct fields
    // and function signatures in canonical form.
    let mut rewritten: Vec<Vec<Spanned<Declaration>>> = Vec::with_capacity(n);
    for (mi, m) in g.modules.iter().enumerate() {
        let mut rw = Rewriter {
            scope: &scopes[mi],
            exports: &exports,
            variants: &variant_map,
            structs: &BTreeMap::new(),
            fn_sigs: &BTreeMap::new(),
            report: mi == 0,
            diags: Vec::new(),
        };
        let mut decls = Vec::new();
        for d in &m.file.ast.declarations {
            let keep = match &d.node {
                Declaration::Import(_) => false,
                Declaration::Type(_) | Declaration::Enum(_) | Declaration::Function(_) => true,
                _ => mi == 0,
            };
            if !keep {
                continue;
            }
            let mut d = d.clone();
            rw.rewrite_decl_types(&mut d);
            decls.push(d);
        }
        diags.extend(rw.diags);
        rewritten.push(decls);
    }
    // Keep one declaration per canonical name (duplicates were reported).
    for (mi, decls) in rewritten.iter_mut().enumerate() {
        let mut seen: BTreeSet<(bool, String)> = BTreeSet::new();
        decls.retain(|d| match &d.node {
            Declaration::Type(t) => seen.insert((false, t.name.clone())),
            Declaration::Enum(e) => seen.insert((false, e.name.clone())),
            Declaration::Function(f) => seen.insert((true, f.name.clone())),
            _ => true,
        });
        let _ = mi;
    }

    let mut structs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut fn_sigs: BTreeMap<String, (Vec<Option<String>>, Option<String>)> = BTreeMap::new();
    for decls in &rewritten {
        for d in decls {
            match &d.node {
                Declaration::Type(t) => {
                    structs.insert(
                        t.name.clone(),
                        t.fields
                            .iter()
                            .map(|f| (f.name.clone(), type_name(&f.ty)))
                            .collect(),
                    );
                }
                Declaration::Function(f) => {
                    fn_sigs.insert(
                        f.name.clone(),
                        (
                            f.params.iter().map(|p| Some(type_name(&p.ty))).collect(),
                            Some(type_name(&f.return_type)),
                        ),
                    );
                }
                _ => {}
            }
        }
    }

    // Pass 2: expressions (variants, qualified variants, function calls).
    for mi in 0..n {
        let mut rw = Rewriter {
            scope: &scopes[mi],
            exports: &exports,
            variants: &variant_map,
            structs: &structs,
            fn_sigs: &fn_sigs,
            report: mi == 0,
            diags: Vec::new(),
        };
        let mut decls = std::mem::take(&mut rewritten[mi]);
        let intent_params: HashMap<String, Vec<Param>> = decls
            .iter()
            .filter_map(|d| match &d.node {
                Declaration::Intent(i) => Some((i.name.clone(), i.params.clone())),
                _ => None,
            })
            .collect();
        for d in &mut decls {
            rw.rewrite_decl_exprs(d, &intent_params);
        }
        diags.extend(rw.diags);
        rewritten[mi] = decls;
    }

    // Assemble: imported modules (dependencies first), then the root.
    let mut program = Vec::new();
    let mut foreign = Vec::new();
    for &mi in &g.order {
        for d in &rewritten[mi] {
            let (canonical, kind) = match &d.node {
                Declaration::Type(t) => (t.name.clone(), SymbolKind::Type),
                Declaration::Enum(e) => (e.name.clone(), SymbolKind::Enum),
                Declaration::Function(f) => (f.name.clone(), SymbolKind::Function),
                _ => continue,
            };
            let name = match kind {
                SymbolKind::Function => exports[mi]
                    .functions
                    .iter()
                    .find(|(_, c)| **c == canonical)
                    .map(|(n, _)| n.clone()),
                _ => exports[mi]
                    .types
                    .iter()
                    .find(|(_, (c, _))| *c == canonical)
                    .map(|(n, _)| n.clone()),
            }
            .unwrap_or_else(|| canonical.clone());
            foreign.push(ForeignSymbol {
                canonical,
                module: g.modules[mi].file.path.clone(),
                name,
                kind,
            });
            program.push(d.clone());
        }
    }
    let imported_decls = program.len();
    program.extend(rewritten[0].iter().cloned());

    let enums = enum_decl
        .iter()
        .map(|(canonical, (mi, name, lifecycle))| EnumOrigin {
            canonical: canonical.clone(),
            module: g.modules[*mi].file.path.clone(),
            name: name.clone(),
            variants: variant_map[canonical].clone(),
            lifecycle: *lifecycle,
            imported: *mi != 0,
        })
        .collect();

    let root = &g.modules[0].file;
    ResolvedFile {
        path: root.path.clone(),
        source: root.source.clone(),
        ast: root.ast.clone(),
        program: Program {
            declarations: program,
        },
        imported_decls,
        imports: g.root_imports,
        foreign,
        enums,
        diagnostics: diags,
    }
}

fn merge_res(map: &mut HashMap<String, Res>, name: &str, canonical: &str) {
    match map.get_mut(name) {
        None => {
            map.insert(name.to_string(), Res::One(canonical.to_string()));
        }
        Some(Res::One(c)) if c == canonical => {}
        Some(Res::One(c)) => {
            let prev = c.clone();
            map.insert(
                name.to_string(),
                Res::Ambiguous(vec![prev, canonical.to_string()]),
            );
        }
        Some(Res::Ambiguous(cs)) => {
            if !cs.iter().any(|c| c == canonical) {
                cs.push(canonical.to_string());
            }
        }
    }
}

fn type_name(t: &TypeExpr) -> String {
    match t {
        TypeExpr::Named(n) => n.clone(),
        TypeExpr::Qualified(m, n) => format!("{m}.{n}"),
        TypeExpr::Generic(n, _) => n.clone(),
    }
}

const BUILTIN_TYPES: [&str; 5] = ["Int", "Bool", "String", "Seq", "Set"];

// ── Rewriting ───────────────────────────────────────────────────

struct Rewriter<'a> {
    scope: &'a Scope,
    exports: &'a [Exports],
    variants: &'a BTreeMap<String, Vec<(String, String)>>,
    /// canonical struct → field → canonical type name
    structs: &'a BTreeMap<String, BTreeMap<String, String>>,
    /// canonical function → (param types, return type)
    fn_sigs: &'a BTreeMap<String, (Vec<Option<String>>, Option<String>)>,
    /// Report diagnostics (only for the root file; imported files are
    /// diagnosed when they are checked themselves).
    report: bool,
    diags: Vec<Diagnostic>,
}

type Locals = HashMap<String, String>;

impl Rewriter<'_> {
    fn emit(&mut self, d: Diagnostic) {
        if self.report {
            self.diags.push(d);
        }
    }

    fn rewrite_type(&mut self, t: &mut TypeExpr, span: &Span) {
        match t {
            TypeExpr::Named(n) => {
                if BUILTIN_TYPES.contains(&n.as_str()) {
                    return;
                }
                match self.scope.types.get(n.as_str()) {
                    Some(Res::One(c)) => *n = c.clone(),
                    Some(Res::Ambiguous(cs)) => {
                        let msg = format!(
                            "type `{n}` is ambiguous: it is imported from more than one file ({}); write it qualified as `alias.{n}`",
                            cs.join(", ")
                        );
                        self.emit(error("E0013", msg, span));
                    }
                    None => {}
                }
            }
            TypeExpr::Qualified(alias, name) => {
                let Some(&mi) = self.scope.aliases.get(alias.as_str()) else {
                    let msg = format!(
                        "unknown module `{alias}` in `{alias}.{name}`: no import uses this alias"
                    );
                    self.emit(error("E0012", msg, span));
                    return;
                };
                match self.exports[mi].types.get(name.as_str()) {
                    Some((c, _)) => *t = TypeExpr::Named(c.clone()),
                    None => {
                        let msg = format!("module `{alias}` has no type `{name}`");
                        self.emit(error("E0012", msg, span));
                    }
                }
            }
            TypeExpr::Generic(_, args) => {
                for a in args {
                    self.rewrite_type(a, span);
                }
            }
        }
    }

    fn rewrite_params(&mut self, params: &mut [Param], span: &Span) {
        for p in params {
            self.rewrite_type(&mut p.ty, span);
        }
    }

    fn rewrite_decl_types(&mut self, d: &mut Spanned<Declaration>) {
        let span = d.span.clone();
        match &mut d.node {
            Declaration::Type(t) => {
                for f in &mut t.fields {
                    self.rewrite_type(&mut f.ty, &span);
                }
                if let Some(Res::One(c)) = self.scope.types.get(t.name.as_str()) {
                    t.name = c.clone();
                }
            }
            Declaration::Enum(e) => {
                if let Some(Res::One(c)) = self.scope.types.get(e.name.as_str()) {
                    e.name = c.clone();
                }
            }
            Declaration::Function(f) => {
                self.rewrite_params(&mut f.params, &span);
                self.rewrite_type(&mut f.return_type, &span);
                if let Some(Res::One(c)) = self.scope.functions.get(f.name.as_str()) {
                    f.name = c.clone();
                }
            }
            Declaration::Intent(i) => self.rewrite_params(&mut i.params, &span),
            Declaration::Safety(s) => self.rewrite_params(&mut s.params, &span),
            _ => {}
        }
    }

    fn rewrite_decl_exprs(
        &mut self,
        d: &mut Spanned<Declaration>,
        intent_params: &HashMap<String, Vec<Param>>,
    ) {
        match &mut d.node {
            // The clauses use the canonical names, so the declaration must
            // introduce them.
            Declaration::Enum(e) => {
                for v in &mut e.variants {
                    if let Some(c) = self.canonical_variant(&e.name, v) {
                        *v = c;
                    }
                }
            }
            Declaration::Function(f) => {
                let locals = params_locals(&f.params);
                self.rewrite_expr(&mut f.body, &locals, None);
            }
            Declaration::Intent(i) => {
                let locals = params_locals(&i.params);
                for c in &mut i.clauses {
                    self.rewrite_expr(&mut c.node.expr, &locals, None);
                }
            }
            Declaration::Safety(s) => {
                let locals = params_locals(&s.params);
                for inv in &mut s.invariants {
                    self.rewrite_expr(inv, &locals, None);
                }
            }
            Declaration::Theorem(t) => self.rewrite_expr(&mut t.body, &Locals::new(), None),
            Declaration::Axiom(a) => self.rewrite_expr(&mut a.body, &Locals::new(), None),
            Declaration::Example(ex) => {
                let locals = intent_params
                    .get(&ex.intent)
                    .map(|ps| params_locals(ps))
                    .unwrap_or_default();
                for b in ex.given.iter_mut().chain(ex.expect.iter_mut()) {
                    let expected = self.infer(&b.path, &locals);
                    self.rewrite_expr(&mut b.value, &locals, expected.as_deref());
                }
            }
            _ => {}
        }
    }

    /// Enums (canonical) visible in this file that declare `variant`.
    fn variant_candidates(&self, variant: &str) -> Vec<&str> {
        self.scope
            .enums
            .iter()
            .filter(|e| {
                self.variants
                    .get(*e)
                    .is_some_and(|vs| vs.iter().any(|(v, _)| v == variant))
            })
            .map(String::as_str)
            .collect()
    }

    fn canonical_variant(&self, enum_canonical: &str, variant: &str) -> Option<String> {
        self.variants
            .get(enum_canonical)?
            .iter()
            .find(|(v, _)| v == variant)
            .map(|(_, c)| c.clone())
    }

    fn is_enum(&self, ty: &str) -> bool {
        self.variants.contains_key(ty)
    }

    /// Best-effort canonical type name of an expression (no diagnostics).
    fn infer(&self, e: &Spanned<Expr>, locals: &Locals) -> Option<String> {
        match &e.node {
            Expr::IntLit(_) => Some("Int".into()),
            Expr::BoolLit(_) => Some("Bool".into()),
            Expr::StringLit(_) => Some("String".into()),
            Expr::Ident(n) => {
                if let Some(t) = locals.get(n) {
                    return Some(t.clone());
                }
                match self.variant_candidates(n).as_slice() {
                    [one] => Some(one.to_string()),
                    _ => None,
                }
            }
            Expr::Prime(inner) | Expr::Paren(inner) => self.infer(inner, locals),
            Expr::FieldAccess(base, field) => {
                if let Expr::Ident(x) = &base.node {
                    if !locals.contains_key(x) {
                        if let Some(en) = self.qualified_variant_enum(x, field) {
                            return Some(en);
                        }
                    }
                }
                let bt = self.infer(base, locals)?;
                self.structs.get(&bt)?.get(field).cloned()
            }
            Expr::Call(name, _) => {
                let c = match self.scope.functions.get(name.as_str()) {
                    Some(Res::One(c)) => c.clone(),
                    _ => name.clone(),
                };
                self.fn_sigs.get(&c).and_then(|(_, r)| r.clone())
            }
            Expr::IfThenElse(_, t, _) => self.infer(t, locals),
            Expr::BinOp(_, op, _) => match op {
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod => {
                    Some("Int".into())
                }
                _ => Some("Bool".into()),
            },
            Expr::UnaryOp(UnaryOp::Neg, _) => Some("Int".into()),
            Expr::UnaryOp(UnaryOp::Not, _) | Expr::Forall(..) | Expr::Exists(..) => {
                Some("Bool".into())
            }
            Expr::Index(..) => None,
        }
    }

    /// `alias.Variant` / `Enum.Variant`: the enum it denotes, if unique.
    fn qualified_variant_enum(&self, qualifier: &str, variant: &str) -> Option<String> {
        if let Some(&mi) = self.scope.aliases.get(qualifier) {
            let hits: Vec<&String> = self.exports[mi]
                .types
                .values()
                .filter(|(c, k)| {
                    *k == SymbolKind::Enum
                        && self
                            .variants
                            .get(c)
                            .is_some_and(|vs| vs.iter().any(|(v, _)| v == variant))
                })
                .map(|(c, _)| c)
                .collect();
            return match hits.as_slice() {
                [one] => Some((*one).clone()),
                _ => None,
            };
        }
        if let Some(Res::One(c)) = self.scope.types.get(qualifier) {
            if self.canonical_variant(c, variant).is_some() {
                return Some(c.clone());
            }
        }
        None
    }

    fn rewrite_expr(&mut self, e: &mut Spanned<Expr>, locals: &Locals, expected: Option<&str>) {
        let span = e.span.clone();
        match &mut e.node {
            Expr::Ident(n) => {
                if locals.contains_key(n.as_str()) {
                    return;
                }
                if let Some(en) = expected.filter(|t| self.is_enum(t)) {
                    if let Some(c) = self.canonical_variant(en, n) {
                        *n = c;
                        return;
                    }
                }
                let cands: Vec<String> = self
                    .variant_candidates(n)
                    .into_iter()
                    .map(str::to_string)
                    .collect();
                match cands.as_slice() {
                    [] => {}
                    [one] => {
                        if let Some(c) = self.canonical_variant(one, n) {
                            *n = c;
                        }
                    }
                    many => {
                        let msg = format!(
                            "enum variant `{n}` is ambiguous: declared by {}; compare it with a typed value or write `Enum.{n}` / `alias.{n}`",
                            many.join(", ")
                        );
                        self.emit(error("E0013", msg, &span));
                    }
                }
            }
            Expr::FieldAccess(base, field) => {
                if let Expr::Ident(x) = &base.node {
                    if !locals.contains_key(x.as_str()) {
                        let qualifier = x.clone();
                        if let Some(en) = self.qualified_variant_enum(&qualifier, field) {
                            let c = self.canonical_variant(&en, field).unwrap_or(field.clone());
                            e.node = Expr::Ident(c);
                            return;
                        }
                        if self.scope.aliases.contains_key(qualifier.as_str()) {
                            let msg = format!(
                                "module `{qualifier}` has no enum variant `{field}` (or more than one enum declares it)"
                            );
                            self.emit(error("E0012", msg, &span));
                            return;
                        }
                    }
                }
                self.rewrite_expr(base, locals, None);
            }
            Expr::BinOp(l, op, r) => {
                if matches!(op, BinOp::Eq | BinOp::Neq) {
                    let lt = self.infer(l, locals);
                    let rt = self.infer(r, locals);
                    self.rewrite_expr(l, locals, rt.as_deref());
                    self.rewrite_expr(r, locals, lt.as_deref());
                } else {
                    self.rewrite_expr(l, locals, None);
                    self.rewrite_expr(r, locals, None);
                }
            }
            Expr::Prime(inner) | Expr::Paren(inner) => self.rewrite_expr(inner, locals, expected),
            Expr::UnaryOp(_, inner) => self.rewrite_expr(inner, locals, None),
            Expr::Index(b, i) => {
                self.rewrite_expr(b, locals, None);
                self.rewrite_expr(i, locals, None);
            }
            Expr::IfThenElse(c, t, f) => {
                self.rewrite_expr(c, locals, None);
                self.rewrite_expr(t, locals, expected);
                self.rewrite_expr(f, locals, expected);
            }
            Expr::Forall(vars, body) | Expr::Exists(vars, body) => {
                let mut inner = locals.clone();
                for v in vars.iter_mut() {
                    self.rewrite_type(&mut v.ty, &span);
                    inner.insert(v.name.clone(), type_name(&v.ty));
                }
                self.rewrite_expr(body, &inner, None);
            }
            Expr::Call(name, args) => {
                match self.scope.functions.get(name.as_str()) {
                    Some(Res::One(c)) => *name = c.clone(),
                    Some(Res::Ambiguous(cs)) => {
                        let msg = format!(
                            "function `{name}` is ambiguous: it is imported from more than one file ({})",
                            cs.join(", ")
                        );
                        self.emit(error("E0013", msg, &span));
                    }
                    None => {}
                }
                let params = self.fn_sigs.get(name.as_str()).map(|(p, _)| p.clone());
                for (k, a) in args.iter_mut().enumerate() {
                    let exp = params.as_ref().and_then(|p| p.get(k).cloned().flatten());
                    self.rewrite_expr(a, locals, exp.as_deref());
                }
            }
            Expr::IntLit(_) | Expr::BoolLit(_) | Expr::StringLit(_) => {}
        }
    }
}

/// The name `variant` of enum `enum_name` was declared under, undoing the
/// `<Enum>__` prefix a shared name gets in a flattened program.
pub fn declared_variant<'v>(enum_name: &str, variant: &'v str) -> &'v str {
    variant
        .strip_prefix(enum_name)
        .and_then(|v| v.strip_prefix("__"))
        .unwrap_or(variant)
}

fn params_locals(params: &[Param]) -> Locals {
    params
        .iter()
        .map(|p| (p.name.clone(), type_name(&p.ty)))
        .collect()
}

/// 1-based line and column of a byte offset.
pub fn line_col(source: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in source.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
}

// ── Programs (directories) ──────────────────────────────────────

/// A diagnostic attributed to a file.
#[derive(Debug, Clone)]
pub struct FileDiagnostic {
    pub file: PathBuf,
    pub diagnostic: Diagnostic,
}

/// Every `.intent` file under `dir`, sorted, recursively.
pub fn discover(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&d)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        entries.sort();
        for p in entries {
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x == "intent") {
                out.push(normalize(&p));
            }
        }
    }
    out.sort();
    Ok(out)
}

#[derive(Debug, Default, serde::Serialize)]
pub struct ProgramStructure {
    pub files: usize,
    pub goals: usize,
    pub unclaimed_intents: Vec<String>,
    pub unclaimed_safeties: Vec<String>,
    pub goals_without_realizer: Vec<String>,
    pub unknown_realizers: Vec<String>,
    pub duplicate_names: Vec<String>,
    #[serde(flatten)]
    pub product: crate::product::ProductSummary,
    pub safety_concerns: Vec<crate::safety::SafetyConcern>,
    #[serde(flatten)]
    pub lifecycle: crate::structure::LifecycleSummary,
}

/// Cross-file checks over the resolved files of one program:
///
/// - `E0014` an `intent` / `safety` / `theorem` name declared twice;
/// - `W0010` a `realized_by` entry naming nothing (error under `strict`);
/// - `S0009` a goal with an empty `realized_by`;
/// - `S0001` an intent / safety no goal of the program claims;
/// - `E0016`, `W0015`, `S0011`–`S0013` the `product` declaration, see
///   [`crate::product::check_product`];
/// - `S0014`–`S0016` operations that can break a safety rule, see
///   [`crate::safety`];
/// - `S0003`–`S0008` lifecycle checks per `@lifecycle` enum, over the
///   intents of every file that uses it.
pub fn check_program_level(
    files: &[ResolvedFile],
    strict: bool,
) -> (Vec<FileDiagnostic>, ProgramStructure) {
    let soft = if strict {
        DiagLevel::Error
    } else {
        DiagLevel::Warning
    };
    let mut out = Vec::new();
    let mut summary = ProgramStructure {
        files: files.len(),
        ..Default::default()
    };
    let push = |out: &mut Vec<FileDiagnostic>, f: &ResolvedFile, d: Diagnostic| {
        out.push(FileDiagnostic {
            file: f.path.clone(),
            diagnostic: d,
        })
    };

    // Rule names are program-wide: realized_by and clause IDs refer to them.
    let mut realizers: BTreeMap<String, (PathBuf, usize)> = BTreeMap::new();
    for f in files {
        for d in f.own_decls() {
            let name = match &d.node {
                Declaration::Intent(i) => &i.name,
                Declaration::Safety(s) => &s.name,
                Declaration::Theorem(t) => &t.name,
                _ => continue,
            };
            let (line, _) = line_col(&f.source, d.span.start);
            if let Some((pf, pl)) = realizers.get(name) {
                summary.duplicate_names.push(name.clone());
                push(
                    &mut out,
                    f,
                    diag(
                        DiagLevel::Error,
                        "E0014",
                        format!("duplicate declaration `{name}`: rule names must be unique across the program"),
                        &d.span,
                        vec![format!("first declared at {}:{pl}", pf.display())],
                    ),
                );
                continue;
            }
            realizers.insert(name.clone(), (f.path.clone(), line));
        }
    }

    let decls: Vec<&[Spanned<Declaration>]> = files.iter().map(|f| f.own_decls()).collect();
    let (found, product) = crate::product::check_product(&decls, true, strict);
    summary.product = product;
    for (i, d) in found {
        push(&mut out, &files[i], d);
    }

    for (i, span, c) in crate::safety::check_safety(files) {
        if let Some(d) = c.diagnostic(&span, strict) {
            push(&mut out, &files[i], d);
        }
        summary.safety_concerns.push(c);
    }

    // Goals.
    let mut claimed: BTreeSet<String> = BTreeSet::new();
    let mut ids: BTreeMap<String, &Path> = BTreeMap::new();
    for f in files {
        for d in f.own_decls() {
            let Declaration::Goal(g) = &d.node else {
                continue;
            };
            summary.goals += 1;
            if let Some(id) = crate::annotations::goal_id(g) {
                // Two in one file are reported with that file's annotations.
                let first = *ids.entry(id.clone()).or_insert(&f.path);
                if first != f.path {
                    push(
                        &mut out,
                        f,
                        crate::annotations::duplicate_goal_id(&id, &d.span),
                    );
                }
            }
            if g.realized_by.is_empty() {
                summary.goals_without_realizer.push(g.name.clone());
                push(
                    &mut out,
                    f,
                    diag(
                        soft,
                        "S0009",
                        format!("goal `{}` has no `realized_by`", g.name),
                        &d.span,
                        vec!["a goal nothing realizes is a wish, not a requirement — list the intents or safeties that achieve it".into()],
                    ),
                );
            }
            for r in &g.realized_by {
                if realizers.contains_key(r) {
                    claimed.insert(r.clone());
                } else {
                    summary.unknown_realizers.push(format!("{}: {r}", g.name));
                    push(
                        &mut out,
                        f,
                        diag(
                            soft,
                            "W0010",
                            format!("goal `{}` realized_by references unknown declaration `{r}`", g.name),
                            &d.span,
                            vec!["no file of the program declares an `intent`, `safety` or `theorem` with this name".into()],
                        ),
                    );
                }
            }
        }
    }
    for f in files {
        for d in f.own_decls() {
            let (name, kind) = match &d.node {
                Declaration::Intent(i) => (&i.name, "intent"),
                Declaration::Safety(s) => (&s.name, "safety"),
                _ => continue,
            };
            if claimed.contains(name) {
                continue;
            }
            if kind == "intent" {
                summary.unclaimed_intents.push(name.clone());
            } else {
                summary.unclaimed_safeties.push(name.clone());
            }
            push(
                &mut out,
                f,
                diag(
                    soft,
                    "S0001",
                    format!("{kind} `{name}` is not claimed by any goal"),
                    &d.span,
                    vec!["no `goal` in the program lists it in `realized_by` — either a goal forgot its realizer, or this rule exists without a stated purpose".into()],
                ),
            );
        }
    }

    // Lifecycles, merged over every file that sees the enum.
    let machines = crate::lifecycle::machines(files);
    let enums: BTreeSet<(PathBuf, String)> = files
        .iter()
        .flat_map(|f| &f.enums)
        .filter(|e| e.lifecycle)
        .map(|e| (e.module.clone(), e.name.clone()))
        .collect();
    for (module, name) in &enums {
        let shown = module.to_string_lossy().replace('\\', "/");
        let over: Vec<&crate::lifecycle::Machine> = machines
            .iter()
            .filter(|m| m.state_enum.name == *name && m.state_enum.file == shown)
            .collect();
        // Report at the enum's declaration when it is part of the program.
        let (file, span) = files
            .iter()
            .find(|f| f.path == *module)
            .and_then(|f| {
                f.own_decls().iter().find_map(|d| match &d.node {
                    Declaration::Enum(e) if e.name == *name => Some((f, d.span.clone())),
                    _ => None,
                })
            })
            .map(|(f, s)| (f.path.clone(), s))
            .unwrap_or_else(|| (module.clone(), Span::new(0, 0)));
        let mut diags = Vec::new();
        crate::structure::check_lifecycle(
            &over,
            name,
            span,
            soft,
            &mut diags,
            &mut summary.lifecycle,
        );
        out.extend(diags.into_iter().map(|d| FileDiagnostic {
            file: file.clone(),
            diagnostic: d,
        }));
    }

    (out, summary)
}

pub(crate) fn rename_idents(e: &mut Spanned<Expr>, map: &HashMap<&str, &str>) {
    match &mut e.node {
        Expr::Ident(n) => {
            if let Some(v) = map.get(n.as_str()) {
                *n = v.to_string();
            }
        }
        Expr::Prime(i) | Expr::Paren(i) | Expr::UnaryOp(_, i) => rename_idents(i, map),
        Expr::FieldAccess(b, _) => rename_idents(b, map),
        Expr::Index(a, b) | Expr::BinOp(a, _, b) => {
            rename_idents(a, map);
            rename_idents(b, map);
        }
        Expr::IfThenElse(a, b, c) => {
            rename_idents(a, map);
            rename_idents(b, map);
            rename_idents(c, map);
        }
        Expr::Forall(_, b) | Expr::Exists(_, b) => rename_idents(b, map),
        Expr::Call(_, args) => {
            for a in args {
                rename_idents(a, map);
            }
        }
        Expr::IntLit(_) | Expr::BoolLit(_) | Expr::StringLit(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve_mem(files: &[(&str, &str)], root: &str) -> ResolvedFile {
        let mut loader = Loader::new();
        for (p, s) in files {
            loader.insert_source(Path::new(p), s).expect("parse");
        }
        resolve_file(&mut loader, Path::new(root)).expect("load")
    }

    fn codes(r: &ResolvedFile) -> Vec<String> {
        r.diagnostics.iter().map(|d| d.code.clone()).collect()
    }

    const CONCEPTS: &str = r#"
        enum ProductStatus { Active, Retired }
        type Product { productId: Int  orgId: Int  status: ProductStatus }
    "#;

    #[test]
    fn qualified_import_resolves_types_and_variants() {
        let r = resolve_mem(
            &[
                ("p/concepts.intent", CONCEPTS),
                (
                    "p/rules.intent",
                    r#"
                    import "./concepts.intent" as catalog
                    intent RetireKeepsId(p: catalog.Product) {
                      require p.status == Active
                      ensure p.status' == catalog.Retired
                      invariant p.productId' == p.productId
                    }
                "#,
                ),
            ],
            "p/rules.intent",
        );
        assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
        assert_eq!(r.imported_decls, 2);
        let Declaration::Intent(i) = &r.own_decls()[0].node else {
            panic!()
        };
        assert_eq!(i.params[0].ty, TypeExpr::Named("Product".into()));
    }

    #[test]
    fn missing_import_and_unknown_alias_are_errors() {
        let r = resolve_mem(
            &[(
                "p/rules.intent",
                r#"
                import "./nope.intent" as x
                intent A(p: y.Product) { require true }
            "#,
            )],
            "p/rules.intent",
        );
        assert_eq!(codes(&r), vec!["E0010", "E0012"]);
    }

    #[test]
    fn cycle_is_reported() {
        let r = resolve_mem(
            &[
                ("p/a.intent", "import \"./b.intent\"\ntype A { x: Int }"),
                ("p/b.intent", "import \"./a.intent\"\ntype B { y: Int }"),
            ],
            "p/a.intent",
        );
        assert_eq!(codes(&r), vec!["E0011"]);
    }

    #[test]
    fn duplicate_type_in_one_file_is_an_error() {
        let r = resolve_mem(
            &[("p/t.intent", "enum S { A, B }\nenum S { A, B }")],
            "p/t.intent",
        );
        assert_eq!(codes(&r), vec!["E0014"]);
    }

    #[test]
    fn colliding_names_are_renamed_and_need_qualification() {
        let r = resolve_mem(
            &[
                (
                    "p/a.intent",
                    "enum State { Active, Closed }\ntype Doc { s: State }",
                ),
                (
                    "p/b.intent",
                    "enum State { Active, Gone }\ntype Item { s: State }",
                ),
                (
                    "p/r.intent",
                    r#"
                    import "./a.intent"
                    import "./b.intent"
                    intent Close(d: Doc, i: b.Item) {
                      require d.s == Active
                      require i.s == Active
                      ensure d.s' == Closed
                    }
                    intent Bad(x: State) { require x == Active }
                "#,
                ),
            ],
            "p/r.intent",
        );
        // `State` is ambiguous; everything typed resolves.
        assert_eq!(codes(&r), vec!["E0013", "E0013"]);
        let Declaration::Intent(i) = &r.own_decls()[0].node else {
            panic!()
        };
        let text: Vec<String> = i
            .clauses
            .iter()
            .map(|c| crate::analysis::expr_to_text(&c.node.expr))
            .collect();
        assert_eq!(
            text,
            vec![
                "(d.s == a__State__Active)",
                "(i.s == b__State__Active)",
                "(d.s' == Closed)"
            ]
        );
    }

    /// Two enums of one file with a value of the same name.
    #[test]
    fn a_shared_variant_resolves_by_type_or_qualified_and_is_declared() {
        let src = |clause: &str| {
            format!(
                "enum Phase {{ Unspecified, Running }}\nenum Layout {{ Unspecified, Flat }}\n\
                 type Job {{ phase: Phase  layout: Layout }}\n\
                 intent I(j: Job, p: Phase) {{ require {clause} }}"
            )
        };
        let cases = [
            ("j.phase == Unspecified && j.layout == Unspecified", vec![]),
            ("j.layout != Layout.Unspecified", vec![]),
            (
                "j.phase == (if p == Running then Unspecified else p)",
                vec![],
            ),
            ("Unspecified == Unspecified", vec!["E0013", "E0013"]),
        ];
        for (clause, expected) in cases {
            let r = resolve_mem(&[("p/a.intent", &src(clause))], "p/a.intent");
            assert_eq!(codes(&r), expected, "{clause}");
            if expected.is_empty() {
                let undefined = crate::typeck::check_program(&r.program);
                assert!(undefined.is_empty(), "{clause}: {undefined:?}");
            }
        }
    }

    #[test]
    fn local_declaration_shadows_import() {
        let r = resolve_mem(
            &[
                ("p/a.intent", "type Decision { allowed: Bool }"),
                (
                    "p/r.intent",
                    r#"
                    import "./a.intent"
                    type Decision { ok: Bool }
                    intent X(d: Decision, e: a.Decision) { require d.ok && e.allowed }
                "#,
                ),
            ],
            "p/r.intent",
        );
        assert!(r.diagnostics.is_empty(), "{:?}", r.diagnostics);
        let Declaration::Intent(i) = &r.own_decls()[1].node else {
            panic!()
        };
        assert_eq!(i.params[0].ty, TypeExpr::Named("Decision".into()));
        assert_eq!(i.params[1].ty, TypeExpr::Named("a__Decision".into()));
    }
}
