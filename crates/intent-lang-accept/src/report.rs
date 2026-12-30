//! `intent.acceptance_report` (acceptance RFC 4.3, D9/D10): merge test
//! results back onto requirement clause IDs and goals. The subject of the
//! report is the requirement, never the test function.
//!
//! One report covers one intent file and any number of sources: the
//! generated tests of each binding (in-process, black-box) and external
//! coverage from hand-written tests. Each clause lists every source that
//! exercised it; its status is the merge of theirs.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::binding::Adapter;
use crate::codegen::{BranchReach, ConditionEntry, Gap, Manifest};
use crate::coverage::{CoverageFormat, ExternalCoverage};

// ── JUnit parsing (minimal) ───────────────────────────────────

/// One generated test as the runner reported it.
#[derive(Debug, Clone)]
pub struct TestResult {
    pub name: String,
    pub failure: Option<String>,
    /// Condition branches the test recorded.
    pub observed: Vec<Observed>,
}

/// Whether branch `branch` of clause `clause_id`'s condition held in a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub clause_id: String,
    pub branch: usize,
    pub held: bool,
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
    /// Every scenario passed, but the clause's condition held in none of
    /// them, so nothing was checked. Unlike `ManualPending`, a machine could
    /// check it: with an example, or once the requirement is fixed.
    Unexercised,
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
    /// Why the clause is not known to hold; `None` when it is.
    pub gap: Option<Gap>,
    /// Number of scenarios or external tests that evaluated this clause.
    pub scenarios: usize,
    /// How many of `scenarios` had the clause's condition hold; all of them
    /// for a clause without a condition. `None` when no scenario is known to
    /// and the initial state does not decide it for some.
    pub exercised: Option<usize>,
    /// The condition of a conditional clause, over all bindings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<ConditionResult>,
    pub sources: Vec<ClauseSource>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConditionResult {
    /// One entry per way the condition can hold.
    pub branches: Vec<BranchResult>,
}

#[derive(Debug, Clone, Serialize)]
pub struct BranchResult {
    pub condition: String,
    pub status: BranchStatus,
    /// Evaluated scenarios in which this branch held and, where the
    /// requirements allow it, no other branch did.
    pub exercised: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BranchStatus {
    Exercised,
    Unexercised,
    /// The `require` clauses exclude it; usually a mistake in the
    /// requirements.
    Unreachable,
    /// The clauses contradict each other where it holds.
    Contradictory,
    /// The initial state does not decide whether it held.
    Undetermined,
}

/// What one source says about one clause.
#[derive(Debug, Clone, Serialize)]
pub struct ClauseSource {
    pub source: String,
    pub status: ClauseStatus,
    pub gap: Option<Gap>,
    pub scenarios: usize,
    pub exercised: Option<usize>,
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
    pub unexercised: usize,
    pub blocked: usize,
    pub skipped: usize,
    pub manual_pending: usize,
    /// Generated tests run, over all bindings.
    pub tests_run: usize,
    pub conditions: ConditionSummary,
    /// How many clauses each gap leaves open.
    pub gaps: BTreeMap<Gap, usize>,
    /// Intents the requirements give no `example` for. Their clauses can
    /// still be checked with solved scenarios.
    pub intents_without_example: Vec<String>,
}

/// How well the generated tests exercise the conditional clauses. External
/// coverage does not count here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ConditionSummary {
    /// Machine-checked clauses of the form `A ==> B`.
    pub clauses: usize,
    /// Those whose condition held in no evaluated scenario.
    pub clauses_unexercised: usize,
    /// Those for which that is not known.
    pub clauses_undetermined: usize,
    /// Ways the conditions can hold, by status.
    pub branches: usize,
    pub branches_exercised: usize,
    pub branches_unexercised: usize,
    pub branches_unreachable: usize,
    pub branches_contradictory: usize,
    pub branches_undetermined: usize,
    /// Generated tests that exist to make a condition hold, over all
    /// bindings.
    pub tests_added: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateMode {
    /// Manual-pending, skipped and unexercised clauses fail too.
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

/// Tests that evaluated one clause and its failures as (scenario, message).
#[derive(Default)]
struct Evaluated<'a> {
    tests: BTreeSet<&'a str>,
    failures: Vec<(&'a str, String)>,
}

const NOT_RUN: &str = "test did not run";

/// What one binding's tests say (D9).
struct BindingResult {
    clauses: BTreeMap<String, ClauseSource>,
    conditions: BTreeMap<String, Vec<BranchResult>>,
}

/// `exercised` of a clause evaluated in `tests`.
fn times_exercised(condition: Option<&ConditionEntry>, tests: &BTreeSet<&str>) -> Option<usize> {
    let Some(c) = condition else {
        return Some(tests.len());
    };
    let evaluated = |names: fn(&crate::codegen::BranchEntry) -> &Vec<String>| {
        c.branches
            .iter()
            .flat_map(names)
            .map(String::as_str)
            .filter(|t| tests.contains(t))
            .collect::<BTreeSet<_>>()
            .len()
    };
    match evaluated(|b| &b.tests) {
        0 if evaluated(|b| &b.undetermined_tests) > 0 => None,
        n => Some(n),
    }
}

/// Status, and why, of a condition's clause whose scenarios all passed
/// without the condition holding in any of them.
fn unexercised(c: &ConditionEntry) -> (ClauseStatus, Gap, String) {
    if c.branches.iter().any(|b| !b.tests.is_empty()) {
        return (
            ClauseStatus::Blocked,
            Gap::Blocked,
            "not evaluated where its condition holds — earlier assertions failed in those scenarios"
                .to_string(),
        );
    }
    if let Some(b) = c.branches.iter().find(|b| b.reach == BranchReach::Unknown) {
        return (
            ClauseStatus::Unexercised,
            Gap::ConditionUnknown,
            format!(
                "its condition held in no scenario, and whether it can is not known: {}",
                b.reason.as_deref().unwrap_or("not solved")
            ),
        );
    }
    let all = |r: BranchReach| c.branches.iter().all(|b| b.reach == r);
    let own_reason = || c.branches[0].reason.clone().unwrap_or_default();
    let (gap, reason) = if all(BranchReach::Unreachable) {
        (Gap::ConditionUnreachable, own_reason())
    } else if all(BranchReach::Contradictory) {
        (Gap::ConditionContradictory, own_reason())
    } else {
        (
            Gap::ConditionUnexercised,
            "its condition held in no scenario — add an example in which it does".to_string(),
        )
    };
    (ClauseStatus::Unexercised, gap, reason)
}

/// `c` with the tests that recorded a branch moved to where they belong.
fn with_observations(c: &ConditionEntry, results: &[TestResult]) -> ConditionEntry {
    let observed = |test: &str, branch: usize| {
        let r = results.iter().find(|r| r.name == test)?;
        let mut of_branch = r.observed.iter().filter(|o| o.branch == branch);
        of_branch
            .find(|o| o.clause_id == c.clause_id)
            .map(|o| o.held)
    };
    let holds = |test: &String, branch: usize| {
        let b = &c.branches[branch];
        if b.undetermined_tests.contains(test) {
            observed(test, branch)
        } else {
            Some(b.tests.contains(test))
        }
    };
    let mut out = c.clone();
    for (k, b) in out.branches.iter_mut().enumerate() {
        for t in std::mem::take(&mut b.undetermined_tests) {
            match holds(&t, k) {
                Some(true) => b.tests.push(t),
                Some(false) => {}
                None => b.undetermined_tests.push(t),
            }
        }
        let apart = |t: &&String| b.apart_from.iter().all(|o| holds(t, *o) == Some(false));
        b.tests_apart = b.tests.iter().filter(apart).cloned().collect();
    }
    out
}

fn branch_results(c: &ConditionEntry, tests: &BTreeSet<&str>) -> Vec<BranchResult> {
    let count = |names: &[String]| names.iter().filter(|t| tests.contains(t.as_str())).count();
    c.branches
        .iter()
        .map(|b| {
            let exercised = count(&b.tests_apart);
            let status = match b.reach {
                _ if exercised > 0 => BranchStatus::Exercised,
                BranchReach::Unreachable => BranchStatus::Unreachable,
                BranchReach::Contradictory => BranchStatus::Contradictory,
                _ if count(&b.undetermined_tests) > 0 => BranchStatus::Undetermined,
                _ => BranchStatus::Unexercised,
            };
            BranchResult {
                condition: b.condition.clone(),
                status,
                exercised,
                reason: b.reason.clone().filter(|_| exercised == 0),
            }
        })
        .collect()
}

fn evaluate_binding(run: &BindingRun) -> BindingResult {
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
            None => Some(NOT_RUN.to_string()),
            Some(r) => r.failure.clone(),
        };
        let Some(msg) = failure else {
            for id in &t.clause_ids {
                runs.entry(id).or_default().tests.insert(&t.name);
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
                entry.tests.insert(&t.name);
                entry.failures.push((&t.scenario, first_line(&msg)));
            }
        }
    }

    let entries: Vec<ConditionEntry> = manifest
        .conditions
        .iter()
        .map(|c| with_observations(c, results))
        .collect();
    let condition_of: BTreeMap<&str, &ConditionEntry> =
        entries.iter().map(|c| (c.clause_id.as_str(), c)).collect();
    let mut conditions = BTreeMap::new();
    let mut out: BTreeMap<String, ClauseSource> = BTreeMap::new();
    for (id, Evaluated { tests, failures }) in runs {
        let condition = condition_of.get(id).copied();
        let exercised = times_exercised(condition, &tests);
        let (mut detail, mut scenario, mut reason) = (None, None, None);
        let gap;
        let status = match (failures.first(), condition) {
            (Some((sc, msg)), _) => {
                detail = Some(msg.clone());
                scenario = Some(sc.to_string());
                gap = Some(if failures.iter().all(|(_, m)| m == NOT_RUN) {
                    Gap::NotRun
                } else {
                    Gap::Violated
                });
                ClauseStatus::Failed
            }
            (None, _) if tests.is_empty() => {
                reason =
                    Some("not evaluated — earlier assertions failed in every scenario".to_string());
                gap = Some(Gap::Blocked);
                ClauseStatus::Blocked
            }
            (None, Some(c)) if exercised == Some(0) => {
                let (status, g, why) = unexercised(c);
                gap = Some(g);
                reason = Some(why);
                status
            }
            _ => {
                // Passed, but nobody knows whether anything was tested.
                gap = exercised.is_none().then_some(Gap::ConditionUnknown);
                ClauseStatus::Passed
            }
        };
        if let Some(c) = condition {
            conditions.insert(id.to_string(), branch_results(c, &tests));
        }
        out.insert(
            id.to_string(),
            ClauseSource {
                source: source.clone(),
                status,
                gap,
                scenarios: tests.len(),
                exercised,
                detail,
                scenario,
                reason,
            },
        );
    }
    // A manual item of a clause that also has machine results keeps the
    // machine verdict.
    for m in &manifest.manual_items {
        out.entry(m.clause_id.clone())
            .or_insert_with(|| ClauseSource {
                source: source.clone(),
                status: ClauseStatus::ManualPending,
                gap: Some(m.gap),
                scenarios: 0,
                exercised: Some(0),
                detail: None,
                scenario: None,
                reason: Some(m.reason.clone()),
            });
    }
    BindingResult {
        clauses: out,
        conditions,
    }
}

fn evaluate_external(cov: &ExternalCoverage) -> BTreeMap<String, ClauseSource> {
    let mut out: BTreeMap<String, ClauseSource> = BTreeMap::new();
    for r in &cov.results {
        let e = out.entry(r.clause.clone()).or_insert_with(|| ClauseSource {
            source: cov.source.clone(),
            status: ClauseStatus::Skipped,
            gap: Some(Gap::Skipped),
            scenarios: 0,
            exercised: Some(0),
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
                    e.gap = None;
                }
            }
            Outcome::Failed(msg) => {
                e.scenarios += 1;
                if e.status != ClauseStatus::Failed {
                    e.status = ClauseStatus::Failed;
                    e.gap = Some(Gap::Violated);
                    e.detail = Some(first_line(msg));
                    e.scenario = Some(r.test.clone());
                }
            }
        }
        // The author of a tagged test vouches that it exercises the clause.
        e.exercised = Some(e.scenarios);
    }
    out
}

/// Merge one binding's branches of a condition into those seen so far. Every
/// binding of an intent file has the same branches in the same order.
fn merge_branches(into: &mut Vec<BranchResult>, from: Vec<BranchResult>) {
    if into.is_empty() {
        *into = from;
        return;
    }
    for (a, b) in into.iter_mut().zip(from) {
        let exercised = a.exercised + b.exercised;
        if a.exercised == 0 && b.exercised > 0 {
            *a = b;
        }
        a.exercised = exercised;
    }
}

fn summarize_conditions(clauses: &[ClauseResult], runs: &[BindingRun]) -> ConditionSummary {
    let mut out = ConditionSummary {
        tests_added: runs
            .iter()
            .flat_map(|r| &r.manifest.tests)
            .filter(|t| t.scenario.starts_with("exercises "))
            .count(),
        ..Default::default()
    };
    for branches in clauses
        .iter()
        .filter_map(|c| Some(&c.condition.as_ref()?.branches))
    {
        let any = |s: BranchStatus| branches.iter().any(|b| b.status == s);
        out.clauses += 1;
        if !any(BranchStatus::Exercised) {
            if any(BranchStatus::Undetermined) {
                out.clauses_undetermined += 1;
            } else {
                out.clauses_unexercised += 1;
            }
        }
        for b in branches {
            out.branches += 1;
            *match b.status {
                BranchStatus::Exercised => &mut out.branches_exercised,
                BranchStatus::Unexercised => &mut out.branches_unexercised,
                BranchStatus::Unreachable => &mut out.branches_unreachable,
                BranchStatus::Contradictory => &mut out.branches_contradictory,
                BranchStatus::Undetermined => &mut out.branches_undetermined,
            } += 1;
        }
    }
    out
}

impl ClauseStatus {
    /// Merge priority, lowest wins: failed anywhere → failed; else passed
    /// anywhere → passed (a clause manual in one binding and passed in
    /// another is covered); else unexercised, blocked, skipped,
    /// manual-pending.
    fn rank(self) -> u8 {
        match self {
            ClauseStatus::Failed => 0,
            ClauseStatus::Passed => 1,
            ClauseStatus::Unexercised => 2,
            ClauseStatus::Blocked => 3,
            ClauseStatus::Skipped => 4,
            ClauseStatus::ManualPending => 5,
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
    let mut conditions: BTreeMap<String, Vec<BranchResult>> = BTreeMap::new();
    let mut sources = Vec::new();
    for run in runs {
        let result = evaluate_binding(run);
        for (id, cs) in result.clauses {
            per_clause.entry(id).or_default().push(cs);
        }
        for (id, branches) in result.conditions {
            merge_branches(conditions.entry(id).or_default(), branches);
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
            let agreeing = || srcs.iter().filter(|s| s.status == status);
            let scenarios = agreeing().map(|s| s.scenarios).sum();
            let exercised = match agreeing().filter_map(|s| s.exercised).sum() {
                0 if agreeing().any(|s| s.exercised.is_none()) => None,
                n => Some(n),
            };
            ClauseResult {
                status,
                detail: decisive.and_then(|s| s.detail.clone()),
                scenario: decisive.and_then(|s| s.scenario.clone()),
                reason: decisive.and_then(|s| s.reason.clone()),
                gap: decisive.and_then(|s| s.gap),
                scenarios,
                exercised,
                condition: conditions
                    .remove(&id)
                    .map(|branches| ConditionResult { branches }),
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
                    Some(
                        ClauseStatus::Unexercised | ClauseStatus::Blocked | ClauseStatus::Skipped,
                    ) => mc.total += 1,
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
        unexercised: count(ClauseStatus::Unexercised),
        blocked: count(ClauseStatus::Blocked),
        skipped: count(ClauseStatus::Skipped),
        manual_pending: count(ClauseStatus::ManualPending),
        tests_run: runs.iter().map(|r| r.results.len()).sum(),
        conditions: summarize_conditions(&clauses, runs),
        gaps: clauses
            .iter()
            .filter_map(|c| c.gap)
            .fold(BTreeMap::new(), |mut m, g| {
                *m.entry(g).or_default() += 1;
                m
            }),
        // Every manifest of one intent file lists the same.
        intents_without_example: runs
            .first()
            .map(|r| r.manifest.intents_without_example.clone())
            .unwrap_or_default(),
    };
    let pending = summary.manual_pending + summary.skipped + summary.unexercised;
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
