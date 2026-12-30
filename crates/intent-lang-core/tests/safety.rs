//! Operations that touch what a safety rule depends on, where the verifier
//! does not look: `S0014`–`S0016`.

use std::path::Path;

use intent_lang_core::program::{resolve_file, Loader, ResolvedFile};
use intent_lang_core::safety::{check_safety, Outcome, SafetyConcern};
use Outcome::*;

fn program(files: &[(&str, String)]) -> Vec<ResolvedFile> {
    let mut loader = Loader::new();
    for (p, s) in files {
        loader.insert_source(Path::new(p), s).expect("parse");
    }
    files
        .iter()
        .map(|(p, _)| {
            let f = resolve_file(&mut loader, Path::new(p)).unwrap();
            assert!(f.diagnostics.is_empty(), "{:?}", f.diagnostics);
            f
        })
        .collect()
}

fn concerns(files: &[(&str, String)]) -> Vec<SafetyConcern> {
    check_safety(&program(files))
        .into_iter()
        .map(|(_, _, c)| c)
        .collect()
}

const DEVICE: &str = "enum Motion { Still, Moving }\n\
    type Device { estop: Bool  motion: Motion  shadow: Int  name: Int }\n";
const RULE: &str = "safety Stopped(d: Device) { invariant d.estop ==> d.motion == Still }\n";

/// The rule lives next to its type; operations are in another file and call
/// the device what they like.
#[test]
fn operations_of_another_file_are_judged_against_the_rule() {
    type Case<'a> = (&'a str, &'a str, Option<(Outcome, &'a [&'a str])>);
    let cases: [Case; 7] = [
        (
            "starts moving during an emergency stop",
            "intent Op(dev: Device) { modifies dev.motion  ensure dev.motion' == Moving }",
            Some((Violates, &[])),
        ),
        (
            "guarded",
            "intent Op(dev: Device) { modifies dev.motion  require dev.estop == false  ensure dev.motion' == Moving }",
            None,
        ),
        (
            "clearing the shadow may clear the emergency stop",
            "intent Op(dev: Device) { modifies dev.shadow, dev.estop  ensure dev.shadow' == 0 }",
            Some((MayViolate, &["dev.estop"])),
        ),
        (
            "keeps the emergency stop",
            "intent Op(dev: Device) { modifies dev.shadow, dev.estop  ensure dev.shadow' == 0  ensure dev.estop' == dev.estop }",
            None,
        ),
        (
            "renames the device",
            "intent Op(dev: Device) { modifies dev.name  ensure dev.name' == 1 }",
            None,
        ),
        (
            "only reads",
            "intent Op(dev: Device, out: Device) { modifies out.name  require dev.estop  ensure out.name' == dev.name }",
            None,
        ),
        (
            "gives no frame",
            "intent Op(dev: Device) { modifies *  ensure dev.shadow' == 0 }",
            Some((MayViolate, &["dev.estop", "dev.motion"])),
        ),
    ];
    for (what, op, expected) in cases {
        let found = concerns(&[
            ("p/device.intent", format!("{DEVICE}{RULE}")),
            ("p/ops.intent", format!("import \"./device.intent\"\n{op}")),
        ]);
        let got: Vec<(Outcome, Vec<&str>)> = found
            .iter()
            .map(|c| {
                (
                    c.outcome,
                    c.undescribed.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        let expected: Vec<(Outcome, Vec<&str>)> =
            expected.into_iter().map(|(o, u)| (o, u.to_vec())).collect();
        assert_eq!(got, expected, "{what}");
        for c in found {
            assert_eq!(c.rule, "Stopped/invariant[0]");
            // The example shows what the rule speaks of, changed or not.
            let shown: Vec<String> = c.example.unwrap().into_iter().map(|v| v.path).collect();
            for path in ["dev.estop", "dev.motion"] {
                assert!(shown.iter().any(|p| p == path), "{what}: {shown:?}");
            }
        }
    }
}

/// The verifier proves the rule here: clearing the stop satisfies it. That
/// the stop may be gone is still worth saying.
#[test]
fn a_proved_rule_still_gets_a_hint_about_what_is_left_open() {
    let ops = |clear: &str| {
        format!(
            "{DEVICE}{RULE}intent Clear(d: Device) {{\n\
             modifies d.shadow, d.motion, d.estop\n\
             ensure d.shadow' == 0\n ensure d.motion' == Still\n{clear}}}"
        )
    };
    let found = concerns(&[("p/a.intent", ops(""))]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].outcome, Undescribed);
    assert_eq!(found[0].undescribed, vec!["d.estop"]);
    assert!(concerns(&[("p/a.intent", ops("ensure d.estop' == d.estop\n"))]).is_empty());
}

/// Same rule, another trade: a shipped order is paid for.
#[test]
fn orders_follow_the_same_rules() {
    let types = "enum Stage { Open, Shipped }\nenum Other { Open }\n\
                 type Order { stage: Stage  paid: Bool  note: Other }\n\
                 type Desk { open: Bool }\n\
                 safety PaidFirst(o: Order) { invariant o.stage == Shipped ==> o.paid }\n\
                 safety DeskOpen(o: Order, k: Desk) { invariant o.stage == Shipped ==> k.open }\n";
    let found = concerns(&[
        ("p/types.intent", types.to_string()),
        (
            "p/ops.intent",
            "import \"./types.intent\"\n\
             intent Refund(a: Order, b: Order) {\n modifies b.paid\n ensure b.paid' == false }\n\
             intent Note(a: Order) { modifies a.note  ensure a.note' == Other.Open }\n\
             @asis intent Legacy(a: Order) { modifies a.paid  ensure a.paid' == false }"
                .to_string(),
        ),
    ]);
    let got: Vec<(&str, &str, Outcome)> = found
        .iter()
        .map(|c| (c.intent.as_str(), c.rule.as_str(), c.outcome))
        .collect();
    assert_eq!(got, vec![("Refund", "PaidFirst/invariant[0]", Violates)]);

    // A rule over an object the operation does not have is left open.
    let found = concerns(&[(
        "p/a.intent",
        format!("{types}intent Ship(x: Order) {{ modifies x.stage  require x.paid  ensure x.stage' == Shipped }}"),
    )]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].rule, "DeskOpen/invariant[0]");
    assert_eq!(found[0].outcome, Undetermined);
    assert!(found[0].reason.as_deref().unwrap().contains("`k`"));
}
