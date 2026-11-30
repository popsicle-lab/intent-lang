//! A compound `require … else reject` gets one reject scenario per way it can
//! fail, not just the one a solver happens to pick: a single witness left
//! "fixed policy with several domains" untested in a real acceptance run.

use intent_lang_core::witness::{program_witnesses, WitnessKind};
use intent_lang_syntax::parse;

const SRC: &str = r#"
enum Policy { Fixed, Global }
type Draft { policy: Policy  count: Int  models: Int  defaultInSet: Bool }
type Rec { stored: Bool }
intent Create(d: Draft, r: Rec) {
  modifies r.stored
  require new_record: r.stored == false
  require domains: (d.policy == Fixed && d.count == 1) || (d.policy == Global && d.count >= 1) else reject
  require models: d.models >= 1 && d.defaultInSet else reject
  ensure created: r.stored' == true
}
"#;

fn rejects(clause: &str) -> Vec<std::collections::BTreeMap<String, String>> {
    let prog = parse(SRC).expect("parse");
    let w = program_witnesses(&prog)
        .into_iter()
        .find(|w| w.intent == "Create")
        .expect("witnesses");
    w.scenarios
        .into_iter()
        .filter(|s| {
            s.kind == WitnessKind::ViolatesRequire && s.clause_ids == [format!("Create/{clause}")]
        })
        .map(|s| s.values)
        .collect()
}

fn int(v: &str) -> i64 {
    v.trim_matches(|c| c == '(' || c == ')')
        .replace(' ', "")
        .parse()
        .unwrap()
}

#[test]
fn conjunction_gets_a_case_per_condition() {
    let cases = rejects("models");
    assert!(cases.iter().any(|v| int(&v["d.models"]) < 1), "{cases:?}");
    assert!(
        cases
            .iter()
            .any(|v| int(&v["d.models"]) >= 1 && v["d.defaultInSet"] == "false"),
        "{cases:?}"
    );
}

#[test]
fn disjunction_of_conjunctions_covers_every_failure_mode() {
    let cases = rejects("domains");
    let has = |p: &str, f: &dyn Fn(i64) -> bool| {
        cases
            .iter()
            .any(|v| v["d.policy"].contains(p) && f(int(&v["d.count"])))
    };
    assert!(has("Fixed", &|n| n < 1), "fixed, no domain: {cases:?}");
    assert!(
        has("Fixed", &|n| n > 1),
        "fixed, several domains: {cases:?}"
    );
    assert!(has("Global", &|n| n < 1), "global, no domain: {cases:?}");
}

#[test]
fn cases_are_distinct_and_labels_unique() {
    let prog = parse(SRC).expect("parse");
    let w = program_witnesses(&prog)
        .into_iter()
        .find(|w| w.intent == "Create")
        .unwrap();
    let mut labels: Vec<_> = w.scenarios.iter().map(|s| s.label.clone()).collect();
    let n = labels.len();
    labels.sort();
    labels.dedup();
    assert_eq!(labels.len(), n, "duplicate labels");
}

#[test]
fn strict_comparison_gets_equal_and_reversed_cases() {
    let src = r#"
type Apply { local: Int  incoming: Int  applied: Bool }
intent ApplyNewer(s: Apply) {
  modifies s.local, s.applied
  require fresh: s.applied == false
  require known: s.local >= 0
  require newer: s.incoming > s.local else reject
  ensure applied: s.applied' == true
}
"#;
    let prog = parse(src).expect("parse");
    let w = program_witnesses(&prog)
        .into_iter()
        .find(|w| w.intent == "ApplyNewer")
        .unwrap();
    let cases: Vec<_> = w
        .scenarios
        .iter()
        .filter(|s| s.kind == WitnessKind::ViolatesRequire && s.clause_ids == ["ApplyNewer/newer"])
        .map(|s| (int(&s.values["s.incoming"]), int(&s.values["s.local"])))
        .collect();
    assert!(cases.iter().any(|(i, l)| i == l), "equal: {cases:?}");
    assert!(cases.iter().any(|(i, l)| i < l), "older: {cases:?}");
}
