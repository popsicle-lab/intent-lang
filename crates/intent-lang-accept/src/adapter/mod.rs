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
use crate::report::{Observed, Stage, TestResult, Violation};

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
    /// Value of [`RECORD_ENV`] for the run.
    pub record: &'a Path,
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

/// Names the file generated tests append their record to. Unset when a
/// developer runs the generated tests directly; then nothing is recorded.
///
/// One tab-separated line per event, the test's name second:
///
/// - `at <test> <stage>`: the test enters a [`Stage`];
/// - `violated <test> <clause> <message>`: the check of a clause failed;
/// - `rejected <test>`: an input every `require` allows was rejected;
/// - `held <test> <clause> <branch> 1|0`: whether a condition held;
/// - `panic <test> <file>:<line>`: where a panic came from (Go).
pub(crate) const RECORD_ENV: &str = "INTENT_ACCEPT_RECORD";

/// Messages of generated tests that are no broken clause.
pub(crate) const UNDECLARED_ERROR: &str =
    "operation returned an error that is not the declared rejection";
pub(crate) const REJECTED_VALID: &str = "operation rejected an input every require allows";

/// Run the tests `manifest` lists, with the runner of its adapter. Test
/// failures are results; `Err` means no trustworthy result exists.
pub fn run_tests(manifest: &Manifest, out_dir: &Path) -> Result<Vec<TestResult>, RunError> {
    let test_file = PathBuf::from(&manifest.test_file);
    let record = out_dir
        .canonicalize()
        .map_err(|source| RunError::Resolve {
            path: out_dir.to_path_buf(),
            source,
        })?
        .join("record.tsv");
    // Left over from an earlier run; there may be none.
    let _ = std::fs::remove_file(&record);
    let mut results = lang(manifest.adapter).run(&RunRequest {
        test_file: &test_file,
        out_dir,
        record: &record,
        test_names: manifest.tests.iter().map(|t| t.name.as_str()).collect(),
    })?;
    let text = std::fs::read_to_string(&record).unwrap_or_default();
    add_record(manifest, &text, &mut results);
    Ok(results)
}

fn add_record(manifest: &Manifest, text: &str, results: &mut Vec<TestResult>) {
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(4, '\t').collect();
        let [event, test, ref rest @ ..] = fields[..] else {
            continue;
        };
        if !manifest.tests.iter().any(|t| t.name == test) {
            continue;
        }
        let i = results.iter().position(|r| r.name == test);
        let i = i.unwrap_or_else(|| {
            // It began, and the runner has no result for it.
            results.push(TestResult {
                name: test.to_string(),
                failure: Some("the test process ended before the test did".to_string()),
                ..TestResult::default()
            });
            results.len() - 1
        });
        let r = &mut results[i];
        match (event, rest) {
            ("at", [stage]) => r.stage = Stage::parse(stage),
            ("violated", [clause, message]) if r.violated.is_none() => {
                r.violated = Some(Violation {
                    clause_id: clause.to_string(),
                    message: message.to_string(),
                });
            }
            ("rejected", []) => r.rejected = true,
            ("panic", [at]) => r.location = Some(shown_location(Path::new("."), at)),
            ("held", [clause, held]) => {
                if let Some((Ok(branch), held)) =
                    held.split_once('\t').map(|(b, h)| (b.parse(), h == "1"))
                {
                    r.observed.push(Observed {
                        clause_id: clause.to_string(),
                        branch,
                        held,
                    });
                }
            }
            _ => {}
        }
    }
}

/// `<path>:<line>` as the runner printed it, relative to `base`, for a report:
/// relative to the working directory, or only the file name outside of it.
pub(crate) fn shown_location(base: &Path, location: &str) -> String {
    // The first `:` before a digit ends the path; a drive letter's does not.
    let bytes = location.as_bytes();
    let end = (1..bytes.len().saturating_sub(1))
        .find(|i| bytes[*i] == b':' && bytes[i + 1].is_ascii_digit())
        .unwrap_or(location.len());
    let (path, line) = location.split_at(end);
    let path = Path::new(path);
    let cwd = Path::new(".").canonicalize().unwrap_or_default();
    let shown = match base.join(path).canonicalize() {
        Ok(full) => match full.strip_prefix(&cwd) {
            Ok(inside) => inside.to_path_buf(),
            Err(_) => PathBuf::from(full.file_name().unwrap_or_default()),
        },
        Err(_) if path.is_relative() => path.to_path_buf(),
        Err(_) => PathBuf::from(path.file_name().unwrap_or_default()),
    };
    format!("{}{line}", shown.to_string_lossy().replace('\\', "/"))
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
        record: &record,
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
