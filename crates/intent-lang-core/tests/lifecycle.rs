//! State machines of a program: merged over files, one per field of a type,
//! and silent about what the clauses do not tell.

use std::path::Path;

use intent_lang_core::lifecycle::{machines, Basis, Machine, TransitionKind};
use intent_lang_core::program::{check_program_level, resolve_file, Loader, ResolvedFile};

fn program(files: &[(&str, &str)]) -> Vec<ResolvedFile> {
    let mut loader = Loader::new();
    for (p, s) in files {
        loader.insert_source(Path::new(p), s).expect("parse");
    }
    files
        .iter()
        .map(|(p, _)| resolve_file(&mut loader, Path::new(p)).unwrap())
        .collect()
}

fn lifecycle_codes(files: &[ResolvedFile]) -> Vec<(String, String)> {
    let (diags, _) = check_program_level(files, false);
    diags
        .into_iter()
        .map(|d| d.diagnostic)
        .filter(|d| ("S0003".."S0009").contains(&d.code.as_str()))
        .map(|d| (d.code, d.message))
        .collect()
}

fn edges(m: &Machine) -> Vec<(Option<&str>, Option<&str>, &str)> {
    m.transitions
        .iter()
        .map(|t| (t.from.as_deref(), t.to.as_deref(), t.operation.as_str()))
        .collect()
}

const TYPES: &str = "@lifecycle enum S { New, Busy, Done }\n\
                     enum Other { New, Old }\n\
                     type Doc { s: S }  type Item { s: S  o: Other }";

#[test]
fn operations_of_several_files_make_one_machine() {
    let files = program(&[
        ("p/types.intent", TYPES),
        ("p/a.intent", "import \"./types.intent\"\nintent Create(d: Doc) { ensure d.s' == S.New }"),
        (
            "p/b.intent",
            "import \"./types.intent\"\nintent Finish(doc: Doc) { require open: doc.s != Done  ensure doc.s' == Done }",
        ),
    ]);
    let all = machines(&files);
    let ids: Vec<&str> = all.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["Doc.s", "Item.s"]);
    let doc = &all[0];
    // `New` is renamed inside each file because two enums share it.
    assert_eq!(
        edges(doc),
        vec![
            (None, Some("New"), "Create"),
            (Some("New"), Some("Done"), "Finish"),
            (Some("Busy"), Some("Done"), "Finish"),
        ]
    );
    assert_eq!(doc.transitions[1].clauses.source, vec!["Finish/open"]);
    assert_eq!(doc.initial.states, vec!["New"]);
    assert_eq!(doc.terminal.states, vec!["Done"]);
    // Nothing moves `Item.s`; that says nothing about where it starts.
    assert!(all[1].transitions.is_empty());
    assert!(all[1]
        .states
        .iter()
        .all(|s| s.initial.is_none() && s.reachable.is_none()));
    let codes = lifecycle_codes(&files);
    assert_eq!(codes.len(), 1, "{codes:?}");
    assert_eq!(codes[0].0, "S0004");
    assert!(codes[0].1.contains("S::Busy"), "{codes:?}");
}

/// As one machine per enum, `Item` finishing would have covered for `Doc`.
#[test]
fn objects_sharing_an_enum_are_judged_separately() {
    let files = program(&[(
        "p/a.intent",
        &format!(
            "{TYPES}\n\
             intent CreateDoc(d: Doc) {{ ensure d.s' == S.New }}\n\
             intent WorkDoc(d: Doc) {{ require d.s == S.New || d.s == Busy  ensure d.s' == Busy }}\n\
             intent CreateItem(i: Item) {{ ensure i.s' == S.New }}\n\
             intent FinishItem(i: Item) {{ require i.s == S.New || i.s == Busy  ensure i.s' == Done }}"
        ),
    )]);
    // `Doc` stays in `Busy`, which is where it ends; `Item` never gets there.
    assert_eq!(machines(&files)[0].terminal.states, vec!["Busy"]);
    let codes = lifecycle_codes(&files);
    assert_eq!(codes.len(), 1, "{codes:?}");
    assert_eq!(
        codes[0].1,
        "`S (Item.s)::Busy` is unreachable from creation"
    );
}

#[test]
fn a_declared_start_and_an_open_question_are_respected() {
    let src = |annotation: &str, extra: &str| {
        format!(
            "{annotation} enum S {{ New, Busy, Done }}\ntype Doc {{ s: S  t: S  ok: Bool }}\n\
             intent Work(d: Doc) {{ require d.s == New  ensure d.s' == Busy }}\n\
             intent Finish(d: Doc) {{ require d.s == Busy  ensure d.s' == Done }}\n{extra}"
        )
    };
    let check = |annotation, extra| {
        let files = program(&[("p/a.intent", &src(annotation, extra))]);
        let codes: Vec<String> = lifecycle_codes(&files).into_iter().map(|c| c.0).collect();
        (codes, machines(&files).remove(0))
    };
    let (codes, m) = check("@lifecycle", "");
    assert_eq!(codes, vec!["S0003"]);
    assert_eq!(m.initial.basis, Basis::None);
    assert!(m.states.iter().all(|s| s.reachable.is_none()));

    let (codes, m) = check("@lifecycle(initial: New)", "");
    assert!(codes.is_empty(), "{codes:?}");
    assert_eq!(m.initial.basis, Basis::Declared);
    assert!(m.states.iter().all(|s| s.reachable == Some(true)));

    // The new state is copied from elsewhere: any state may be reached, and
    // any may be left.
    let copy =
        "intent Copy(d: Doc) { modifies d.s  require d.s == Done || d.ok  ensure d.s' == d.t }";
    let (codes, m) = check("@lifecycle(initial: Busy)", copy);
    assert!(codes.is_empty(), "{codes:?}");
    let open = m
        .transitions
        .iter()
        .find(|t| t.operation == "Copy")
        .unwrap();
    assert_eq!(open.kind, TransitionKind::Undetermined);
    assert!(open.reason.is_some());
    assert_eq!(m.states[0].reachable, None);
    assert_eq!(m.terminal.basis, Basis::None);
}

#[test]
fn types_of_one_name_get_distinct_ids() {
    let files = program(&[
        ("p/a.intent", "@lifecycle enum S { A, B }\ntype T { s: S }"),
        ("p/b.intent", "@lifecycle enum S { A, B }\ntype T { s: S }"),
    ]);
    let ids: Vec<String> = machines(&files).into_iter().map(|m| m.id).collect();
    assert_eq!(ids, vec!["p/a.intent#T.s", "p/b.intent#T.s"]);
}
