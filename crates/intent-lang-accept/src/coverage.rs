//! External coverage (R13): results of hand-written tests (simulation,
//! system scenarios, browser tests) tagged with the clause IDs they check,
//! merged into the acceptance report next to the generated tests.
//!
//! Two input forms:
//! - JUnit XML where a test case names its clauses as
//!   `<property name="intent" value="<clause id>"/>` (pytest
//!   `record_property`, Playwright annotations of type `intent`); untagged
//!   test cases are counted and otherwise ignored;
//! - JSON of kind `intent.external_coverage`.
//!
//! A failed test does not show by itself that the clause was violated: its
//! set-up may have broken. The test has to say so, with the JUnit property
//! `intent.violated` or the JSON field `origin`.

use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};

use intent_lang_core::analysis::clause_index;
use intent_lang_core::vcgen::intent_frame;
use intent_lang_syntax::ast::{Declaration, Program};
use serde::{Deserialize, Serialize};

use crate::check::Finding;
use crate::report::{parse_junit, Origin, Outcome, Stage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CoverageFormat {
    Junit,
    Json,
}

#[derive(Debug, Clone)]
pub struct CoverageResult {
    pub clause: String,
    pub test: String,
    pub outcome: Outcome,
    /// What a failure means; of no interest for other outcomes.
    pub origin: Origin,
    pub stage: Option<Stage>,
    /// The test saw another clause violated first.
    pub blocked: bool,
}

#[derive(Debug, Clone)]
pub struct ExternalCoverage {
    /// Source label in the report: the JSON `source`, else the file name.
    pub source: String,
    pub file: String,
    pub format: CoverageFormat,
    pub results: Vec<CoverageResult>,
    /// JUnit test cases without an `intent` property.
    pub untagged: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonCoverage {
    kind: String,
    #[serde(default)]
    source: Option<String>,
    results: Vec<JsonResult>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JsonResult {
    clause: String,
    test: String,
    status: JsonStatus,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    origin: Option<Origin>,
    #[serde(default)]
    stage: Option<Stage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum JsonStatus {
    Passed,
    Failed,
    Skipped,
}

const JSON_KIND: &str = "intent.external_coverage";

#[derive(Debug)]
pub enum CoverageError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Json {
        path: PathBuf,
        source: serde_json::Error,
    },
    WrongKind {
        path: PathBuf,
        found: String,
    },
    UnknownFormat {
        path: PathBuf,
    },
}

impl fmt::Display for CoverageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CoverageError::Io { path, source } => {
                write!(f, "cannot read coverage file {}: {source}", path.display())
            }
            CoverageError::Json { path, source } => {
                write!(f, "invalid coverage JSON {}: {source}", path.display())
            }
            CoverageError::WrongKind { path, found } => write!(
                f,
                "{}: kind is `{found}`, expected `{JSON_KIND}`",
                path.display()
            ),
            CoverageError::UnknownFormat { path } => write!(
                f,
                "{}: coverage must be JUnit XML (`.xml`) or `{JSON_KIND}` JSON (`.json`)",
                path.display()
            ),
        }
    }
}

impl std::error::Error for CoverageError {}

pub fn load_coverage(path: &Path) -> Result<ExternalCoverage, CoverageError> {
    let format = match path.extension().and_then(|e| e.to_str()) {
        Some("xml") => CoverageFormat::Junit,
        Some("json") => CoverageFormat::Json,
        _ => {
            return Err(CoverageError::UnknownFormat {
                path: path.to_path_buf(),
            })
        }
    };
    let text = std::fs::read_to_string(path).map_err(|source| CoverageError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let file = path.to_string_lossy().replace('\\', "/");
    match format {
        CoverageFormat::Junit => {
            let mut results = Vec::new();
            let mut untagged = 0;
            for case in parse_junit(&text) {
                let values = |key: &str| -> Vec<&String> {
                    let of_key = case.properties.iter().filter(|(k, _)| k == key);
                    of_key.map(|(_, v)| v).collect()
                };
                let violated = values("intent.violated");
                let mut tags = values("intent");
                tags.extend(
                    violated
                        .iter()
                        .filter(|v| !tags.contains(v))
                        .copied()
                        .collect::<Vec<_>>(),
                );
                if tags.is_empty() {
                    untagged += 1;
                }
                results.extend(tags.into_iter().map(|clause| CoverageResult {
                    clause: clause.clone(),
                    test: case.name.clone(),
                    outcome: case.outcome.clone(),
                    origin: match () {
                        _ if violated.contains(&clause) => Origin::Violation,
                        _ if case.errored => Origin::Error,
                        _ => Origin::Unknown,
                    },
                    stage: None,
                    blocked: !violated.is_empty() && !violated.contains(&clause),
                }));
            }
            Ok(ExternalCoverage {
                source: file_name,
                file,
                format,
                results,
                untagged,
            })
        }
        CoverageFormat::Json => {
            let doc: JsonCoverage =
                serde_json::from_str(&text).map_err(|source| CoverageError::Json {
                    path: path.to_path_buf(),
                    source,
                })?;
            if doc.kind != JSON_KIND {
                return Err(CoverageError::WrongKind {
                    path: path.to_path_buf(),
                    found: doc.kind,
                });
            }
            Ok(ExternalCoverage {
                source: doc.source.unwrap_or(file_name),
                file,
                format,
                results: doc
                    .results
                    .into_iter()
                    .map(|r| CoverageResult {
                        clause: r.clause,
                        test: r.test,
                        origin: r.origin.unwrap_or(Origin::Unknown),
                        stage: r.stage,
                        blocked: false,
                        outcome: match r.status {
                            JsonStatus::Passed => Outcome::Passed,
                            JsonStatus::Failed => Outcome::Failed(
                                r.detail.unwrap_or_else(|| "test failed".to_string()),
                            ),
                            JsonStatus::Skipped => Outcome::Skipped,
                        },
                    })
                    .collect(),
                untagged: 0,
            })
        }
    }
}

/// Every ID a test may claim to cover: clause IDs, `<Intent>/frame` for
/// intents with a `modifies` frame, `<Intent>/example[i]`.
pub fn acceptance_ids(prog: &Program) -> BTreeSet<String> {
    let mut ids: BTreeSet<String> = clause_index(prog).into_iter().map(|c| c.id).collect();
    let mut examples: std::collections::BTreeMap<&str, usize> = Default::default();
    for d in &prog.declarations {
        match &d.node {
            Declaration::Intent(i) if intent_frame(i).is_some() => {
                ids.insert(format!("{}/frame", i.name));
            }
            Declaration::Example(ex) => {
                let n = examples.entry(&ex.intent).or_default();
                ids.insert(format!("{}/example[{n}]", ex.intent));
                *n += 1;
            }
            _ => {}
        }
    }
    ids
}

/// `B0008`: a tag naming no clause of the requirements (dangling), e.g.
/// after a clause was renamed. One finding per distinct tag.
pub fn check_coverage(prog: &Program, coverage: &ExternalCoverage) -> Vec<Finding> {
    let ids = acceptance_ids(prog);
    let dangling: BTreeSet<&str> = coverage
        .results
        .iter()
        .map(|r| r.clause.as_str())
        .filter(|c| !ids.contains(*c))
        .collect();
    dangling
        .into_iter()
        .map(|clause| {
            let tests: Vec<&str> = coverage
                .results
                .iter()
                .filter(|r| r.clause == clause)
                .map(|r| r.test.as_str())
                .collect();
            Finding {
                level: "error",
                code: "B0008",
                entry: format!("coverage.\"{}\"", coverage.source),
                message: format!(
                    "`{clause}` names no clause in the requirements (tagged on {})",
                    tests.join(", ")
                ),
            }
        })
        .collect()
}
