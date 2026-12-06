//! `intent.acceptance_report` (acceptance RFC 4.3, D9/D10): merge test
//! results back onto requirement clause IDs and goals. The subject of the
//! report is the requirement, never the test function.
//!
//! One report covers one intent file and any number of sources: the
//! generated tests of each binding (in-process, black-box) and external
//! coverage from hand-written tests. Each clause lists every source that
//! exercised it; its status is the merge of theirs.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::binding::Adapter;
use crate::codegen::Manifest;
use crate::coverage::{CoverageFormat, ExternalCoverage};

// ── JUnit parsing (minimal) ───────────────────────────────────

/// One generated test as the runner reported it.
#[derive(Debug, Clone)]
pub struct TestResult {
    pub name: String,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed(String),
    Skipped,
}

#[derive(Debug, Clone)]
pub struct JunitCase {
    pub name: String,
    pub outcome: Outcome,
    /// `<property name=… value=…/>` of the test case, in order.
    pub properties: Vec<(String, String)>,
}

/// Parse JUnit XML just enough: test case name, outcome with the failure
/// message, properties.
pub fn parse_junit(xml: &str) -> Vec<JunitCase> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<testcase") {
        rest = &rest[start..];
        let Some(tag_end) = rest.find('>') else {
            break;
        };
        let tag = &rest[..tag_end + 1];
        let name = extract_attr(tag, "name").unwrap_or_default();
        let body = if tag.ends_with("/>") {
            ""
        } else {
            let body_end = rest.find("</testcase>").unwrap_or(rest.len());
            &rest[tag_end + 1..body_end]
        };
        let outcome = if let Some(fpos) = body.find("<failure").or_else(|| body.find("<error")) {
            let ftag_end = body[fpos..].find('>').map_or(body.len(), |i| fpos + i + 1);
            let msg = extract_attr(&body[fpos..ftag_end], "message")
                .unwrap_or_else(|| "test failed".to_string());
            Outcome::Failed(msg)
        } else if body.contains("<skipped") {
            Outcome::Skipped
        } else {
            Outcome::Passed
        };
        let properties = body
            .split("<property ")
            .skip(1)
            .filter_map(|p| {
                let tag = format!(" {}", &p[..p.find('>').unwrap_or(p.len())]);
                Some((extract_attr(&tag, "name")?, extract_attr(&tag, "value")?))
            })
            .collect();
        out.push(JunitCase {
            name,
            outcome,
            properties,
        });
        rest = &rest[tag_end + 1..];
    }
    out
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    // Require a preceding delimiter so `name=` never matches `classname=`.
    let needle = format!(" {attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let end = tag[start..].find('"')? + start;
    Some(unescape_xml(&tag[start..end]))
}

fn unescape_xml(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#10;", "\n")
        .replace("&amp;", "&")
}

// ── Report structures (RFC 4.3) ───────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClauseStatus {
    /// Every exercising scenario passed.
    Passed,
    /// At least one scenario failed.
    Failed,
    /// Never evaluated: earlier assertions in every test failed first.
    Blocked,
    /// Only skipped external tests claim it.
    Skipped,
    /// Not machine-checkable, on the manual checklist.
    ManualPending,
}

#[derive(Debug, Clone, Serialize)]
pub struct AcceptanceReport {
    pub kind: String,
    pub file: String,
    pub sources: Vec<SourceInfo>,
    pub clauses: Vec<ClauseResult>,
    pub goals: Vec<GoalResult>,
    pub summary: Summary,
    pub gate: Gate,
}

/// Where results came from. For bindings, `machine_clauses` against
/// `manual_items` is how much of the requirements the adapter could check.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum SourceInfo {
    Binding {
        name: String,
        file: String,
        adapter: Adapter,
        tests_run: usize,
        machine_clauses: usize,
        manual_items: usize,
    },
    External {
        name: String,
        file: String,
        format: CoverageFormat,
        results: usize,
        untagged: usize,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ClauseResult {
    pub id: String,
    pub status: ClauseStatus,
    /// The failure message, from the first failing source.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// Number of scenarios or external tests that exercised this clause.
    pub scenarios: usize,
    pub sources: Vec<ClauseSource>,
}

/// What one source says about one clause.
#[derive(Debug, Clone, Serialize)]
pub struct ClauseSource {
    pub source: String,
    pub status: ClauseStatus,
    pub scenarios: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GoalResult {
    pub name: String,
    pub machine: MachineCount,
    pub manual: ManualCount,
}

#[derive(Debug, Clone, Serialize)]
pub struct MachineCount {
    pub passed: usize,
    pub failed: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ManualCount {
    pub confirmed: usize,
    pub pending: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub passed: usize,
    pub failed: usize,
    pub blocked: usize,
    pub skipped: usize,
    pub manual_pending: usize,
    /// Generated tests run, over all bindings.
    pub tests_run: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateMode {
    /// Manual-pending and skipped clauses fail too.
    Strict,
    Lenient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Pass,
    PassWithPending,
    Fail,
}

impl GateMode {
    pub fn as_str(self) -> &'static str {
        match self {
            GateMode::Strict => "strict",
            GateMode::Lenient => "lenient",
        }
    }
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::PassWithPending => "pass-with-pending",
            Verdict::Fail => "fail",
        }
    }
}

/// What the generated tests are expected to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Expect {
    /// The implementation is done: the clause verdicts decide the gate.
    Pass,
    /// The tests were generated before the implementation (the red step of
    /// a spec run): the gate passes when at least one generated test ran
    /// and none passed. A test passing now checks nothing the code does not
    /// already do, or the feature exists already. External coverage and
    /// manual items do not count.
    Fail,
}

impl Expect {
    pub fn as_str(self) -> &'static str {
        match self {
            Expect::Pass => "pass",
            Expect::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Gate {
    pub mode: GateMode,
    pub expect: Expect,
    pub verdict: Verdict,
    /// Under `expect: fail`, the generated tests that passed, as
    /// `<binding>:<test>`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unexpected_passes: Vec<String>,
}

/// One binding's manifest with the results of running its tests.
pub struct BindingRun<'a> {
    pub manifest: &'a Manifest,
    pub results: &'a [TestResult],
}

// ── Merge ─────────────────────────────────────────────────────

/// Evaluated scenarios of one clause and its failures as (scenario, message).
#[derive(Default)]
struct Evaluated<'a> {
    scenarios: usize,
    failures: Vec<(&'a str, String)>,
}

/// Clause → what one binding's tests say about it (D9).
fn evaluate_binding(run: &BindingRun) -> BTreeMap<String, ClauseSource> {
    let BindingRun { manifest, results } = run;
    let source = &manifest.binding_name;
    let by_name: BTreeMap<&str, &TestResult> =
        results.iter().map(|r| (r.name.as_str(), r)).collect();

    let mut runs: BTreeMap<&str, Evaluated> = manifest
        .machine_clause_ids
        .iter()
        .map(|id| (id.as_str(), Evaluated::default()))
        .collect();
    for t in &manifest.tests {
        let failure = match by_name.get(t.name.as_str()) {
            // Never ran (collection error): a failure on all its clauses;
            // silent loss would fake green.
            None => Some("test did not run".to_string()),
            Some(r) => r.failure.clone(),
        };
        let Some(msg) = failure else {
            for id in &t.clause_ids {
                runs.entry(id).or_default().scenarios += 1;
            }
            continue;
        };
        // Attribute precisely: assert messages carry `clause <id>`.
        // Unblamed clauses in a failed test were never evaluated (asserts
        // run in order); with zero evaluated scenarios they are `blocked`.
        let blamed: Vec<&String> = t
            .clause_ids
            .iter()
            .filter(|id| msg.contains(&format!("clause {id} ")))
            .collect();
        for id in &t.clause_ids {
            if blamed.is_empty() || blamed.contains(&id) {
                let entry = runs.entry(id).or_default();
                entry.scenarios += 1;
                entry.failures.push((&t.scenario, first_line(&msg)));
            }
        }
    }

    let mut out: BTreeMap<String, ClauseSource> = runs
        .into_iter()
        .map(
            |(
                id,
                Evaluated {
                    scenarios,
                    failures,
                },
            )| {
                let (status, detail, scenario, reason) = match failures.first() {
                    Some((sc, msg)) => (
                        ClauseStatus::Failed,
                        Some(msg.clone()),
                        Some(sc.to_string()),
                        None,
                    ),
                    None if scenarios == 0 => (
                        ClauseStatus::Blocked,
                        None,
                        None,
                        Some(
                            "not evaluated — earlier assertions failed in every scenario"
                                .to_string(),
                        ),
                    ),
                    None => (ClauseStatus::Passed, None, None, None),
                };
                let cs = ClauseSource {
                    source: source.clone(),
                    status,
                    scenarios,
                    detail,
                    scenario,
                    reason,
                };
                (id.to_string(), cs)
            },
        )
        .collect();
    // A manual item of a clause that also has machine results keeps the
    // machine verdict.
    for m in &manifest.manual_items {
        out.entry(m.clause_id.clone())
            .or_insert_with(|| ClauseSource {
                source: source.clone(),
                status: ClauseStatus::ManualPending,
                scenarios: 0,
                detail: None,
                scenario: None,
                reason: Some(m.reason.clone()),
            });
    }
    out
}

fn evaluate_external(cov: &ExternalCoverage) -> BTreeMap<String, ClauseSource> {
    let mut out: BTreeMap<String, ClauseSource> = BTreeMap::new();
    for r in &cov.results {
        let e = out.entry(r.clause.clone()).or_insert_with(|| ClauseSource {
            source: cov.source.clone(),
            status: ClauseStatus::Skipped,
            scenarios: 0,
            detail: None,
            scenario: None,
            reason: None,
        });
        match &r.outcome {
            Outcome::Skipped => {}
            Outcome::Passed => {
                e.scenarios += 1;
                if e.status == ClauseStatus::Skipped {
                    e.status = ClauseStatus::Passed;
                }
            }
            Outcome::Failed(msg) => {
                e.scenarios += 1;
                if e.status != ClauseStatus::Failed {
                    e.status = ClauseStatus::Failed;
                    e.detail = Some(first_line(msg));
                    e.scenario = Some(r.test.clone());
                }
            }
        }
    }
    out
}

impl ClauseStatus {
    /// Merge priority, lowest wins: failed anywhere → failed; else passed
    /// anywhere → passed (a clause manual in one binding and passed in
    /// another is covered); else blocked, skipped, manual-pending.
    fn rank(self) -> u8 {
        match self {
            ClauseStatus::Failed => 0,
            ClauseStatus::Passed => 1,
            ClauseStatus::Blocked => 2,
            ClauseStatus::Skipped => 3,
            ClauseStatus::ManualPending => 4,
        }
    }
}

/// Merge the results of every binding run and external coverage of one
/// intent file onto its clause IDs and goals.
pub fn build_report(
    file: &str,
    runs: &[BindingRun],
    external: &[ExternalCoverage],
    gate_mode: GateMode,
    expect: Expect,
) -> AcceptanceReport {
    let mut per_clause: BTreeMap<String, Vec<ClauseSource>> = BTreeMap::new();
    let mut sources = Vec::new();
    for run in runs {
        for (id, cs) in evaluate_binding(run) {
            per_clause.entry(id).or_default().push(cs);
        }
        let m = run.manifest;
        sources.push(SourceInfo::Binding {
            name: m.binding_name.clone(),
            file: m.binding_file.clone(),
            adapter: m.adapter,
            tests_run: run.results.len(),
            machine_clauses: m.machine_clause_ids.len(),
            manual_items: m.manual_items.len(),
        });
    }
    for cov in external {
        for (id, cs) in evaluate_external(cov) {
            per_clause.entry(id).or_default().push(cs);
        }
        sources.push(SourceInfo::External {
            name: cov.source.clone(),
            file: cov.file.clone(),
            format: cov.format,
            results: cov.results.len(),
            untagged: cov.untagged,
        });
    }

    let clauses: Vec<ClauseResult> = per_clause
        .into_iter()
        .map(|(id, srcs)| {
            let status = srcs
                .iter()
                .map(|s| s.status)
                .min_by_key(|s| s.rank())
                .unwrap_or(ClauseStatus::ManualPending);
            let decisive = srcs.iter().find(|s| s.status == status);
            let scenarios = srcs
                .iter()
                .filter(|s| s.status == status)
                .map(|s| s.scenarios)
                .sum();
            ClauseResult {
                status,
                detail: decisive.and_then(|s| s.detail.clone()),
                scenario: decisive.and_then(|s| s.scenario.clone()),
                reason: decisive.and_then(|s| s.reason.clone()),
                scenarios,
                id,
                sources: srcs,
            }
        })
        .collect();

    // Goal rollup via realized_by (D9); every manifest of one intent file
    // carries the same goals.
    let mut goal_clauses: BTreeMap<&str, &[String]> = BTreeMap::new();
    for run in runs {
        for (g, ids) in &run.manifest.goal_clauses {
            goal_clauses.insert(g, ids);
        }
    }
    let status_of: BTreeMap<&str, ClauseStatus> =
        clauses.iter().map(|c| (c.id.as_str(), c.status)).collect();
    let goals = goal_clauses
        .into_iter()
        .map(|(goal, ids)| {
            let mut mc = MachineCount {
                passed: 0,
                failed: 0,
                total: 0,
            };
            let mut pending = 0;
            for id in ids {
                match status_of.get(id.as_str()) {
                    Some(ClauseStatus::Passed) => {
                        mc.passed += 1;
                        mc.total += 1;
                    }
                    Some(ClauseStatus::Failed) => {
                        mc.failed += 1;
                        mc.total += 1;
                    }
                    Some(ClauseStatus::Blocked | ClauseStatus::Skipped) => mc.total += 1,
                    Some(ClauseStatus::ManualPending) => pending += 1,
                    // Clause exists but produced no test and no manual item
                    // (e.g. plain require) — not an acceptance subject.
                    None => {}
                }
            }
            GoalResult {
                name: goal.to_string(),
                machine: mc,
                manual: ManualCount {
                    confirmed: 0,
                    pending,
                },
            }
        })
        .collect();

    let count = |s: ClauseStatus| clauses.iter().filter(|c| c.status == s).count();
    let summary = Summary {
        passed: count(ClauseStatus::Passed),
        failed: count(ClauseStatus::Failed),
        blocked: count(ClauseStatus::Blocked),
        skipped: count(ClauseStatus::Skipped),
        manual_pending: count(ClauseStatus::ManualPending),
        tests_run: runs.iter().map(|r| r.results.len()).sum(),
    };
    let pending = summary.manual_pending + summary.skipped;
    let unexpected_passes: Vec<String> = match expect {
        Expect::Pass => Vec::new(),
        Expect::Fail => runs
            .iter()
            .flat_map(|r| {
                r.results
                    .iter()
                    .filter(|t| t.failure.is_none())
                    .map(|t| format!("{}:{}", r.manifest.binding_name, t.name))
            })
            .collect(),
    };
    let verdict = match (expect, gate_mode) {
        (Expect::Fail, _) if summary.tests_run == 0 || !unexpected_passes.is_empty() => {
            Verdict::Fail
        }
        (Expect::Fail, _) => Verdict::Pass,
        _ if summary.failed > 0 => Verdict::Fail,
        (_, GateMode::Strict) if pending > 0 => Verdict::Fail,
        (_, GateMode::Lenient) if pending > 0 => Verdict::PassWithPending,
        _ => Verdict::Pass,
    };

    AcceptanceReport {
        kind: "intent.acceptance_report".to_string(),
        file: file.to_string(),
        sources,
        clauses,
        goals,
        summary,
        gate: Gate {
            mode: gate_mode,
            expect,
            verdict,
            unexpected_passes,
        },
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or(s).trim().to_string()
}
