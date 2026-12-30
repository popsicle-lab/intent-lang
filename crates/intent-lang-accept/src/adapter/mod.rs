//! Language adapters: how a planned case is written and run in one test
//! framework. What is tested is decided once in `crate::codegen`; an
//! adapter must not add, drop or reorder checks, or reports from two
//! adapters over one intent file would stop being comparable.

mod go;
mod python;
mod rust;

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use intent_lang_syntax::ast::Param;

use crate::binding::{fill_template, Adapter, Binding, OpBinding};
use crate::codegen::{
    slug, Case, GenError, GenRequest, InitValue, Lit, Manifest, StatePath, Untranslatable,
};
use crate::replay::ReplayPlan;
use crate::report::{Observed, TestResult};

/// What a case renderer may read besides the case itself.
pub(crate) struct CaseCx<'a> {
    pub binding: &'a Binding,
    pub op: &'a OpBinding,
    pub params: &'a [Param],
    pub paths: &'a [StatePath<'a>],
}

pub(crate) trait Lang: Sync {
    /// The name the test runner reports for the case `base`
    /// (`<Intent>__<scenario>`).
    fn test_name(&self, base: &str) -> String;
    fn test_path(&self, req: &GenRequest) -> PathBuf;
    fn render_case(&self, cx: &CaseCx, name: &str, case: &Case) -> Result<String, Untranslatable>;
    /// The whole test file around the rendered cases.
    fn file(&self, req: &GenRequest, cases: &str) -> Result<String, GenError>;
    fn run(&self, run: &RunRequest) -> Result<Vec<TestResult>, RunError>;
    fn replay_path(&self, req: &GenRequest) -> PathBuf;
    /// One test that runs `plan` and records what it sees, see
    /// `crate::replay`; goes through [`Lang::file`] like the cases.
    fn render_replay(
        &self,
        binding: &Binding,
        name: &str,
        plan: &ReplayPlan,
    ) -> Result<String, Untranslatable>;
}

pub(crate) fn lang(adapter: Adapter) -> &'static dyn Lang {
    match adapter {
        Adapter::PythonPytest => &python::Python,
        Adapter::GoTest => &go::Go,
        Adapter::RustCargo => &rust::Rust,
    }
}

pub(crate) struct RunRequest<'a> {
    pub test_file: &'a Path,
    pub out_dir: &'a Path,
    /// Value of [`OBSERVED_ENV`] for the run.
    pub observed: &'a Path,
    pub test_names: Vec<&'a str>,
}

#[derive(Debug)]
pub enum RunError {
    Spawn {
        program: &'static str,
        source: std::io::Error,
    },
    Resolve {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The runner failed before reporting any test result: missing tool,
    /// collection or compile error.
    Infra {
        program: &'static str,
        code: Option<i32>,
        output: String,
    },
    ReadResults {
        path: PathBuf,
        source: std::io::Error,
    },
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::Spawn { program, source } => write!(f, "cannot execute {program}: {source}"),
            RunError::Resolve { path, source } => {
                write!(f, "cannot resolve {}: {source}", path.display())
            }
            RunError::Infra {
                program,
                code,
                output,
            } => {
                let code = code.map_or_else(|| "signal".to_string(), |c| c.to_string());
                write!(
                    f,
                    "{program} failed before running tests (exit {code}):\n{output}"
                )
            }
            RunError::ReadResults { path, source } => {
                write!(f, "cannot read test results {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for RunError {}

/// Names the file generated tests append their observations to, one
/// `test<TAB>clause<TAB>branch<TAB>1|0` per line. Unset when a developer runs
/// the generated tests directly; then nothing is recorded.
pub(crate) const OBSERVED_ENV: &str = "INTENT_ACCEPT_OBSERVED";

/// Run the tests `manifest` lists, with the runner of its adapter. Test
/// failures are results; `Err` means no trustworthy result exists.
pub fn run_tests(manifest: &Manifest, out_dir: &Path) -> Result<Vec<TestResult>, RunError> {
    let test_file = PathBuf::from(&manifest.test_file);
    let observed = out_dir
        .canonicalize()
        .map_err(|source| RunError::Resolve {
            path: out_dir.to_path_buf(),
            source,
        })?
        .join("observed.tsv");
    // Left over from an earlier run; there may be none.
    let _ = std::fs::remove_file(&observed);
    let mut results = lang(manifest.adapter).run(&RunRequest {
        test_file: &test_file,
        out_dir,
        observed: &observed,
        test_names: manifest.tests.iter().map(|t| t.name.as_str()).collect(),
    })?;
    let text = std::fs::read_to_string(&observed).unwrap_or_default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        let [test, clause, branch, held] = fields[..] else {
            continue;
        };
        let (Some(r), Ok(branch)) = (results.iter_mut().find(|r| r.name == test), branch.parse())
        else {
            continue;
        };
        r.observed.push(Observed {
            clause_id: clause.to_string(),
            branch,
            held: held == "1",
        });
    }
    Ok(results)
}

/// Run the generated replay: what it recorded, and how the test failed.
pub(crate) fn run_replay(
    lang: &dyn Lang,
    name: &str,
    test_file: &Path,
    out_dir: &Path,
) -> Result<(String, Option<String>), RunError> {
    let resolve = |source| RunError::Resolve {
        path: out_dir.to_path_buf(),
        source,
    };
    std::fs::create_dir_all(out_dir).map_err(resolve)?;
    let record = out_dir.canonicalize().map_err(resolve)?.join("replay.tsv");
    // Left over from an earlier run; there may be none.
    let _ = std::fs::remove_file(&record);
    let results = lang.run(&RunRequest {
        test_file,
        out_dir,
        observed: &record,
        test_names: vec![name],
    })?;
    let failure = results.into_iter().find_map(|r| r.failure);
    Ok((
        std::fs::read_to_string(&record).unwrap_or_default(),
        failure,
    ))
}

/// A call template with the variables of a replay filled in.
pub(crate) fn replay_call(
    binding: &Binding,
    call: &crate::replay::Call,
    ident: &dyn Fn(&str) -> String,
) -> String {
    let mut fills: BTreeMap<&str, String> = call
        .args
        .iter()
        .map(|(p, v)| (p.as_str(), ident(v)))
        .collect();
    if binding.fixture.is_some() {
        fills.insert("world", "world".to_string());
    }
    fill_template(call.template, &fills)
}

/// A read template of a replay.
pub(crate) fn replay_read(binding: &Binding, r: &crate::replay::Read, object: String) -> String {
    let mut fills = BTreeMap::from([("self", object)]);
    if binding.fixture.is_some() {
        fills.insert("world", "world".to_string());
    }
    fill_template(&r.template, &fills)
}

// ── Helpers shared by the renderers ───────────────────────────

/// A double-quoted string literal valid in Python, Go and Rust.
pub(crate) fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The message of a failed assertion; `report` attributes failures by
/// finding `clause <id>` in it.
pub(crate) fn violation(clause_id: &str, message: &str) -> String {
    quote(&format!("clause {clause_id} violated: {message}"))
}

/// `transfer.intent.bind.toml` → `transfer_intent`: names the generated
/// file, so two bindings in one package or crate do not collide.
pub(crate) fn binding_stem(binding_file: &Path) -> String {
    let name = binding_file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = name.strip_suffix(".bind.toml").unwrap_or(&name);
    slug(stem).to_ascii_lowercase()
}

/// Directory of `path`; `.` for a bare file name.
pub(crate) fn dir_of(path: &Path) -> &Path {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

pub(crate) fn canonical_dir(path: &Path) -> Result<PathBuf, GenError> {
    let dir = dir_of(path);
    dir.canonicalize().map_err(|source| GenError::Resolve {
        path: dir.to_path_buf(),
        source,
    })
}

/// `<binding dir>/<meta.target>`: the Go package or Rust crate under test.
pub(crate) fn target_dir(req: &GenRequest) -> PathBuf {
    dir_of(req.binding_file).join(&req.binding.meta.target)
}

/// `sender.balance` → `pre_sender_balance` (Go and Rust snapshots).
pub(crate) fn snapshot_var(prefix: &str, path: &str) -> String {
    format!("{prefix}_{}", path.replace('.', "_"))
}

/// A variant through `enums.<Enum>.variant`; Go and Rust have no other
/// spelling for it.
pub(crate) fn enum_from_binding(
    binding: &Binding,
    ty: Option<&str>,
    variant: &str,
) -> Result<String, Untranslatable> {
    let ty = ty.ok_or_else(|| {
        Untranslatable::new(format!(
            "variant `{variant}` belongs to several enums; write it as `Enum.{variant}`"
        ))
    })?;
    let eb = binding
        .enums
        .get(ty)
        .ok_or_else(|| Untranslatable::new(format!("no enums.{ty} binding")))?;
    Ok(fill_template(
        &eb.variant,
        &BTreeMap::from([("variant", variant.to_string())]),
    ))
}

/// Constructor or literal of one parameter, with field literals rendered
/// by `lit` and `{world}` bound when the binding has a fixture.
pub(crate) fn init_expr(
    binding: &Binding,
    value: &InitValue,
    lit: &dyn Fn(&Lit) -> Result<String, Untranslatable>,
) -> Result<String, Untranslatable> {
    match value {
        InitValue::Scalar(l) => lit(l),
        InitValue::Struct { construct, fields } => {
            let mut fills = BTreeMap::new();
            for (name, l) in fields {
                fills.insert(*name, lit(l)?);
            }
            if binding.fixture.is_some() {
                fills.insert("world", "world".to_string());
            }
            Ok(fill_template(construct, &fills))
        }
    }
}

/// The call template with parameters spelled by `ident`.
pub(crate) fn call_expr(cx: &CaseCx, ident: &dyn Fn(&str) -> String) -> String {
    let mut fills: BTreeMap<&str, String> = cx
        .params
        .iter()
        .map(|p| (p.name.as_str(), ident(&p.name)))
        .collect();
    if cx.binding.fixture.is_some() {
        fills.insert("world", "world".to_string());
    }
    fill_template(&cx.op.call, &fills)
}

/// The read template of `path` for the object `object`.
pub(crate) fn read_expr(cx: &CaseCx, path: &StatePath, object: String) -> String {
    let mut fills = BTreeMap::from([("self", object)]);
    if cx.binding.fixture.is_some() {
        fills.insert("world", "world".to_string());
    }
    fill_template(path.read, &fills)
}

pub(crate) fn indent(lines: &[String], depth: usize, unit: &str) -> String {
    let pad = unit.repeat(depth);
    lines
        .iter()
        .map(|l| {
            if l.is_empty() {
                "\n".to_string()
            } else {
                format!("{pad}{l}\n")
            }
        })
        .collect()
}
