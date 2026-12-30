//! `.intent.bind.toml` — the semantic map between abstract requirements
//! and a concrete implementation (acceptance RFC 4.2, D3/D4).
//!
//! Declarative only: a binding is data, not a program. Reviewable,
//! diffable, committed to git. `{placeholder}`s are filled by codegen
//! with Z3 witness values (D8) or example values (D5).

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize)]
pub struct Binding {
    pub meta: Meta,
    /// Per-test context for systems under test that need a database, a
    /// server or other setup. Templates refer to it as `{world}`.
    #[serde(default)]
    pub fixture: Option<Fixture>,
    /// Type name → constructor template, e.g.
    /// `Account` → `bank_demo.Account(owner={owner}, balance={balance})`
    #[serde(default)]
    pub types: BTreeMap<String, TypeBinding>,
    /// Enum name → how a variant is written in the target language.
    /// Required by `go-test` and `rust-cargo` for every enum value a test
    /// uses; `python-pytest` falls back to the variant name as a string.
    #[serde(default)]
    pub enums: BTreeMap<String, EnumBinding>,
    /// `"Account.balance"` → how to read that abstract state from a
    /// live object. Undeclared state = unobservable → manual item (D7).
    #[serde(default)]
    pub state: BTreeMap<String, StateBinding>,
    /// How to break and restore a connection, for `intent replay`.
    #[serde(default)]
    pub environment: Option<Environment>,
    /// Intent name → operation binding.
    #[serde(default)]
    pub ops: BTreeMap<String, OpBinding>,
    /// Intents deliberately left to manual acceptance, with the reason.
    /// An intent with neither an `ops` entry nor a `manual` entry is a
    /// coverage gap (`intent accept check`, B0005).
    #[serde(default)]
    pub manual: BTreeMap<String, ManualBinding>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ManualBinding {
    pub reason: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Meta {
    pub intent_file: String,
    pub adapter: Adapter,
    /// What the generated tests exercise, per adapter:
    /// `python-pytest` — the module(s) to import;
    /// `go-test` — the package directory, relative to the binding file
    /// (the generated `_test.go` file is written there);
    /// `rust-cargo` — the crate directory (holding `Cargo.toml`), relative
    /// to the binding file (the generated test goes to its `tests/`).
    pub target: String,
    /// Name of this binding in acceptance reports, so that two bindings of
    /// one intent file (in-process and black-box) stay apart when their
    /// results are merged by clause. Defaults to the binding file name.
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Adapter {
    PythonPytest,
    GoTest,
    RustCargo,
}

impl Adapter {
    pub fn as_str(self) -> &'static str {
        match self {
            Adapter::PythonPytest => "python-pytest",
            Adapter::GoTest => "go-test",
            Adapter::RustCargo => "rust-cargo",
        }
    }
}

impl fmt::Display for Adapter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `setup` runs once at the start of every generated test and its value is
/// `{world}`; `teardown` runs at the end of every test, also when an
/// assertion failed. With `async = true` the test body is asynchronous, so
/// templates may `await` (Python: `asyncio.run`; Rust: `#[tokio::test]`).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    pub setup: String,
    #[serde(default)]
    pub teardown: Option<String>,
    #[serde(default, rename = "async")]
    pub is_async: bool,
}

/// Faults a replay cannot produce by itself. It decides which message arrives
/// when; a broken connection the implementation has to be told of. `{channel}`
/// is the channel's name.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    #[serde(default)]
    pub disconnect: Option<String>,
    #[serde(default)]
    pub reconnect: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TypeBinding {
    /// Constructor template with `{field}` placeholders.
    pub construct: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumBinding {
    /// Variant template with a `{variant}` placeholder, e.g.
    /// `bank::Status::{variant}`.
    pub variant: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct StateBinding {
    /// Read template with `{self}` placeholder, e.g. `{self}.balance`.
    pub read: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "RawOpBinding")]
pub struct OpBinding {
    /// Call template with `{param}` placeholders.
    pub call: String,
    /// D3 (rfc-modeling-integrity): the requirement layer declares
    /// "violation ⇒ reject + state unchanged" via `else reject`; the
    /// binding only answers *what rejection looks like here*.
    pub reject: Option<RejectSignal>,
}

/// How the operation signals a rejection. Each form belongs to one adapter
/// (`RejectSignal::adapter`); `intent accept check` reports a mismatch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RejectSignal {
    /// `reject_signal = "raises"`, `error_type = "<exception>"` — Python.
    Raises { error_type: String },
    /// `reject_signal = "returns_error:<expr over {result}>"` — Python.
    ReturnsError { pattern: String },
    /// `reject_signal = "err:<pattern>"` — Rust: the call returns
    /// `Err(<pattern>)`, a pattern naming the error variants.
    Err { pattern: String },
    /// `reject_signal = "errors_is:<target>"` — Go: the call returns an
    /// `error` for which `errors.Is(err, <target>)` holds.
    ErrorsIs { target: String },
}

impl RejectSignal {
    pub fn adapter(&self) -> Adapter {
        match self {
            RejectSignal::Raises { .. } | RejectSignal::ReturnsError { .. } => {
                Adapter::PythonPytest
            }
            RejectSignal::Err { .. } => Adapter::RustCargo,
            RejectSignal::ErrorsIs { .. } => Adapter::GoTest,
        }
    }
}

#[derive(Deserialize)]
struct RawOpBinding {
    call: String,
    #[serde(default)]
    reject_signal: Option<String>,
    #[serde(default)]
    error_type: Option<String>,
}

#[derive(Debug)]
pub enum RejectSignalError {
    RaisesWithoutErrorType,
    ErrorTypeWithoutRaises,
    EmptyArgument(String),
    Unknown(String),
}

impl fmt::Display for RejectSignalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RejectSignalError::RaisesWithoutErrorType => {
                f.write_str("reject_signal = \"raises\" requires error_type")
            }
            RejectSignalError::ErrorTypeWithoutRaises => {
                f.write_str("error_type is only meaningful with reject_signal = \"raises\"")
            }
            RejectSignalError::EmptyArgument(s) => {
                write!(f, "reject_signal `{s}` needs an argument after the colon")
            }
            RejectSignalError::Unknown(s) => write!(
                f,
                "reject_signal must be `raises`, `returns_error:<expr>`, `err:<pattern>` or \
                 `errors_is:<target>`, got `{s}`"
            ),
        }
    }
}

impl TryFrom<RawOpBinding> for OpBinding {
    type Error = RejectSignalError;

    fn try_from(raw: RawOpBinding) -> Result<Self, Self::Error> {
        let reject = match (raw.reject_signal, raw.error_type) {
            (None, None) => None,
            (None, Some(_)) => return Err(RejectSignalError::ErrorTypeWithoutRaises),
            (Some(sig), error_type) if sig == "raises" => Some(RejectSignal::Raises {
                error_type: error_type.ok_or(RejectSignalError::RaisesWithoutErrorType)?,
            }),
            (Some(_), Some(_)) => return Err(RejectSignalError::ErrorTypeWithoutRaises),
            (Some(sig), None) => Some(parse_prefixed_signal(&sig)?),
        };
        Ok(OpBinding {
            call: raw.call,
            reject,
        })
    }
}

fn parse_prefixed_signal(sig: &str) -> Result<RejectSignal, RejectSignalError> {
    let Some((kind, arg)) = sig.split_once(':') else {
        return Err(RejectSignalError::Unknown(sig.to_string()));
    };
    let arg = arg.trim();
    if arg.is_empty() {
        return Err(RejectSignalError::EmptyArgument(sig.to_string()));
    }
    let arg = arg.to_string();
    match kind {
        "returns_error" => Ok(RejectSignal::ReturnsError { pattern: arg }),
        "err" => Ok(RejectSignal::Err { pattern: arg }),
        "errors_is" => Ok(RejectSignal::ErrorsIs { target: arg }),
        _ => Err(RejectSignalError::Unknown(sig.to_string())),
    }
}

#[derive(Debug)]
pub enum BindingError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        source: toml::de::Error,
    },
}

impl fmt::Display for BindingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BindingError::Io { path, source } => {
                write!(f, "cannot read binding file {}: {source}", path.display())
            }
            BindingError::Parse { path, source } => {
                write!(f, "invalid binding {}: {source}", path.display())
            }
        }
    }
}

impl std::error::Error for BindingError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BindingError::Io { source, .. } => Some(source),
            BindingError::Parse { source, .. } => Some(source),
        }
    }
}

pub fn load_binding(path: &Path) -> Result<Binding, BindingError> {
    let text = std::fs::read_to_string(path).map_err(|source| BindingError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    toml::from_str(&text).map_err(|source| BindingError::Parse {
        path: path.to_path_buf(),
        source,
    })
}

impl Binding {
    /// The name results of this binding carry in a merged report: `meta.name`,
    /// else the binding file name.
    pub fn name(&self, binding_file: &Path) -> String {
        match &self.meta.name {
            Some(n) => n.clone(),
            None => binding_file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| binding_file.display().to_string()),
        }
    }
}

/// Fill `{placeholder}`s in a template. Missing keys are left intact so
/// the caller can detect them.
pub fn fill_template(template: &str, values: &BTreeMap<&str, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in values {
        out = out.replace(&format!("{{{k}}}"), v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn op(toml_text: &str) -> Result<OpBinding, toml::de::Error> {
        toml::from_str(toml_text)
    }

    #[test]
    fn reject_signal_forms_parse_into_their_variants() {
        let cases = [
            (
                "call = \"f()\"\nreject_signal = \"raises\"\nerror_type = \"m.E\"",
                RejectSignal::Raises {
                    error_type: "m.E".into(),
                },
            ),
            (
                "call = \"f()\"\nreject_signal = \"returns_error:{result} is None\"",
                RejectSignal::ReturnsError {
                    pattern: "{result} is None".into(),
                },
            ),
            (
                "call = \"f()\"\nreject_signal = \"err:bank::E::A | bank::E::B\"",
                RejectSignal::Err {
                    pattern: "bank::E::A | bank::E::B".into(),
                },
            ),
            (
                "call = \"f()\"\nreject_signal = \"errors_is:ErrRejected\"",
                RejectSignal::ErrorsIs {
                    target: "ErrRejected".into(),
                },
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(op(text).unwrap().reject, Some(expected), "{text}");
        }
        assert_eq!(op("call = \"f()\"").unwrap().reject, None);
    }

    #[test]
    fn malformed_reject_signals_are_parse_errors() {
        let cases = [
            ("reject_signal = \"raises\"", "requires error_type"),
            ("error_type = \"E\"", "only meaningful"),
            (
                "reject_signal = \"err:X\"\nerror_type = \"E\"",
                "only meaningful",
            ),
            ("reject_signal = \"err:\"", "needs an argument"),
            ("reject_signal = \"panics\"", "got `panics`"),
        ];
        for (extra, needle) in cases {
            let err = op(&format!("call = \"f()\"\n{extra}")).unwrap_err();
            assert!(err.message().contains(needle), "{extra}: {}", err.message());
        }
    }
}
