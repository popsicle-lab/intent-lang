//! `intent explore`: operations that are right one by one and wrong together.

use std::path::Path;

use intent_lang_core::explore::config::Config;
use intent_lang_core::explore::{
    explore, Counterexample, Exploration, FindingKind, StepKind, Verdict,
};

fn run(requirements: &str, config: &str, without: &[&str]) -> Exploration {
    let prog = intent_lang_syntax::parse(requirements).unwrap();
    let config: Config = toml::from_str(config).unwrap_or_else(|e| panic!("{e}"));
    let without: Vec<String> = without.iter().map(|s| s.to_string()).collect();
    explore(&prog, &config, &without)
}

fn example(name: &str) -> (String, String) {
    let dir = Path::new("../../examples/explore").join(name);
    let read = |f: String| std::fs::read_to_string(dir.join(f)).unwrap();
    (
        read(format!("{name}.intent")),
        read(format!("{name}.intent.explore.toml")),
    )
}

fn of<'a>(r: &'a Exploration, rule: &str) -> &'a Counterexample {
    r.counterexamples
        .iter()
        .find(|c| c.rule == rule)
        .unwrap_or_else(|| panic!("{rule}: {r:#?}"))
}

/// Stop, release, stop; the release arrives last.
#[test]
fn a_late_release_undoes_a_newer_stop_unless_order_is_checked() {
    let (intent, config) = example("estop");
    let r = run(&intent, &config, &[]);
    assert_eq!(r.verdict, Verdict::NoneFound, "{r:#?}");
    assert!(r.complete);
    assert!(r.properties.iter().all(|p| p.checked > 0 && !p.violated));
    // Requests for the other device got through as well.
    assert!(r.stats.operations["ApplyControl"].applied > 0);
    assert!(r.stats.operations["ApplyControl"].rejected > 0);

    let r = run(&intent, &config, &["ApplyControl/newer"]);
    assert_eq!(r.verdict, Verdict::Violated);
    let c = of(&r, "StopIsNotUndone/invariant[0]");
    let sent: Vec<&str> = c
        .steps
        .iter()
        .filter_map(|s| s.operation.as_deref())
        .collect();
    assert_eq!(c.steps.len(), 6, "{sent:?}");
    let last = c.steps.last().unwrap();
    assert_eq!(last.kind, StepKind::Deliver);
    let message = last.message.as_ref().unwrap();
    assert_eq!(message.label, "control#2");
    assert!(message
        .fields
        .iter()
        .any(|f| f.path == "command" && f.value == "Release"));
    assert_eq!(last.changes[0].path, "device1.stopped");
    assert_eq!(last.changes[0].post.as_deref(), Some("false"));
    assert!(last.pending.is_empty());
}

#[test]
fn a_late_shipment_follows_a_cancelled_order() {
    let (intent, config) = example("orders");
    let r = run(&intent, &config, &[]);
    assert_eq!(r.verdict, Verdict::NoneFound, "{r:#?}");
    let r = run(&intent, &config, &["Ship/still_wanted"]);
    let c = of(&r, "CancelledStaysHome/invariant[0]");
    let ops: Vec<&str> = c
        .steps
        .iter()
        .map(|s| s.operation.as_deref().unwrap())
        .collect();
    assert_eq!(ops, vec!["Pay", "Cancel", "Ship"]);
}

const COUNTER: &str = r#"
type Sender { sent: Int }
type Receiver { got: Int  synced: Bool }
type Note { n: Int }
intent Send(s: Sender, m: Note) {
  ensure s.sent' == s.sent + 1
  ensure m.n' == s.sent + 1
}
intent Receive(r: Receiver, m: Note) { ensure r.got' == r.got + 1  ensure r.synced' == r.synced }
intent Resync(s: Sender, r: Receiver) { ensure r.got' == s.sent  ensure r.synced' }
safety Same(s: Sender, r: Receiver) { invariant s.sent == r.got }
safety Forward(r: Receiver) { invariant r.got' >= r.got }
"#;

fn counter(channel: &str) -> String {
    format!(
        r#"
        [model]
        intent_file = "c.intent"
        max_depth = 8
        [objects.s]
        type = "Sender"
        init = {{ sent = 0 }}
        [objects.r]
        type = "Receiver"
        init = {{ got = 0, synced = false }}
        [actions.Send]
        max = 2
        [channels.notes]
        message = "Note"
        capacity = 2
        send = {{ Send = "m" }}
        deliver = {{ Receive = "m" }}
        {channel}
        [properties]
        always = ["Forward"]
        quiescent = ["Same"]
        "#
    )
}

#[test]
fn each_fault_shows_what_it_breaks() {
    use StepKind::*;
    let resync = "disconnects = 1\nin_flight = \"lose\"\non_reconnect = [\"Resync\"]";
    let cases: [(&str, &str, Option<&[StepKind]>); 6] = [
        ("a perfect channel", "", None),
        (
            "a repeated message",
            "duplicates = 1",
            Some(&[Action, Deliver, Deliver]),
        ),
        ("a lost message", "drops = 1", Some(&[Action, Drop])),
        ("a break that keeps messages", "disconnects = 1", None),
        (
            "a break that loses them",
            "disconnects = 1\nin_flight = \"lose\"",
            Some(&[Action, Disconnect, Reconnect]),
        ),
        // Sent after the reconnect, counted by the resync and then once more.
        (
            "a resync that races with a message",
            resync,
            Some(&[Disconnect, Reconnect, Action, Resync, Deliver]),
        ),
    ];
    for (what, channel, expected) in cases {
        let r = run(COUNTER, &counter(channel), &[]);
        let kinds: Option<Vec<StepKind>> = r
            .counterexamples
            .first()
            .map(|c| c.steps.iter().map(|s| s.kind).collect());
        assert_eq!(kinds.as_deref(), expected, "{what}: {r:#?}");
        assert!(r.complete, "{what}");
    }
    let r = run(COUNTER, &counter(""), &[]);
    assert_eq!(r.not_modeled, vec!["Resync"]);
    assert_eq!(r.faults_off.len(), 4);
}

/// `x` is left open by the clauses: every value it may take is followed.
#[test]
fn open_outcomes_are_all_tried() {
    let src = r#"
        enum Light { Red, Green }
        type Road { light: Light  cars: Int  open: Bool }
        intent Switch(r: Road) { modifies r.light, r.cars  ensure r.light' == Red ==> r.cars' == 0 }
        safety Quiet(r: Road) { invariant r.cars <= 1 }
        safety Dark(r: Road) { invariant r.open ==> r.light == Red }
    "#;
    let config = |domains: &str| {
        format!(
            "[model]\nintent_file = \"r\"\nmax_depth = 3\n[objects.r]\ntype = \"Road\"\n\
             init = {{ light = \"Red\", cars = 0, open = false }}\n[actions.Switch]\n{domains}\n\
             [properties]\nalways = [\"Quiet\", \"Dark\"]"
        )
    };
    let r = run(src, &config("[domains]\n\"Road.cars\" = [0, 1, 2]"), &[]);
    assert_eq!(r.verdict, Verdict::Violated);
    assert_eq!(of(&r, "Quiet/invariant[0]").steps.len(), 1);
    // Red with no cars, and green with none, one or two.
    assert_eq!(r.stats.states, 4);
    let r = run(src, &config(""), &[]);
    assert_eq!(r.verdict, Verdict::Unsupported);
    assert!(r.reason.unwrap().contains("[domains] as \"Road.cars\""));
}

#[test]
fn what_the_requirements_do_not_say_is_a_finding() {
    let base = |receive: &str| {
        format!(
            "type S {{ n: Int }}\ntype R {{ ready: Bool  n: Int }}\ntype M {{ n: Int }}\n\
             intent Send(s: S, m: M) {{ ensure s.n' == s.n + 1  ensure m.n' == s.n }}\n\
             intent Receive(r: R, m: M) {{ {receive} }}\n\
             safety Any(r: R) {{ invariant r.n >= 0 }}"
        )
    };
    let config = r#"
        [model]
        intent_file = "a"
        max_depth = 4
        [objects.s]
        type = "S"
        init = { n = 0 }
        [objects.r]
        type = "R"
        init = { ready = false, n = 0 }
        [actions.Send]
        max = 1
        [channels.c]
        message = "M"
        capacity = 1
        send = { Send = "m" }
        deliver = { Receive = "m" }
        [properties]
        always = ["Any"]
    "#;
    for (receive, kind, rule) in [
        (
            "require ready: r.ready  ensure r.n' == m.n",
            FindingKind::Unspecified,
            "Receive/ready",
        ),
        (
            "modifies r.n  ensure r.n' == m.n  ensure r.n' == m.n + 1",
            FindingKind::NoOutcome,
            "Receive",
        ),
        (
            "ensure r.n' == m.n - 1  invariant small: r.n >= 0",
            FindingKind::Property,
            "Receive/small",
        ),
    ] {
        let r = run(&base(receive), config, &[]);
        let c = of(&r, rule);
        assert_eq!((c.kind, c.steps.len()), (kind, 2), "{receive}");
        assert_eq!(r.verdict, Verdict::Violated);
    }
    let rejecting = base("require ready: r.ready else reject  ensure r.n' == m.n");
    let r = run(&rejecting, config, &[]);
    assert_eq!(r.verdict, Verdict::NoneFound);
    assert_eq!(r.stats.operations["Receive"].applied, 0);
}

#[test]
fn running_out_and_never_checking_are_not_success() {
    let config = counter("drops = 1").replace("max_depth = 8", "max_depth = 8\nmax_states = 5");
    let r = run(COUNTER, &config.replace("quiescent = [\"Same\"]", ""), &[]);
    assert_eq!(r.verdict, Verdict::ResourceExhausted);
    assert!(!r.complete);
    assert_eq!(r.limits_hit.last().unwrap(), "max_states");

    let config = counter("").replace("max_depth = 8", "max_depth = 1");
    let r = run(COUNTER, &config, &[]);
    assert_eq!(r.verdict, Verdict::NoneFound);
    assert!(!r.complete);
    assert!(r.limits_hit.iter().any(|l| l == "max_depth"));

    // No route leads anywhere: the channel never empties.
    let config = counter("route = \"m.n > 5\"").replace("max = 2", "max = 1");
    let r = run(COUNTER, &config, &[]);
    let same = r
        .properties
        .iter()
        .find(|p| p.rule.starts_with("Same"))
        .unwrap();
    assert_eq!(same.checked, 1, "only the start is quiet");
}

#[test]
fn mistakes_and_unsupported_forms_are_named() {
    let cases = [
        (
            COUNTER.to_string(),
            counter("").replace("[actions.Send]", "[actions.Sent]"),
            "no intent `Sent`",
        ),
        (
            COUNTER.to_string(),
            counter("").replace("sent = 0", ""),
            "does not give `sent`",
        ),
        (
            COUNTER.to_string(),
            counter("").replace("sent = 0", "sent = 0, x = 1"),
            "no field `x`",
        ),
        (
            COUNTER.to_string(),
            counter("").replace("sent = 0", "sent = true"),
            "expected an integer",
        ),
        (
            COUNTER.to_string(),
            counter("").replace("\"Same\"", "\"Sane\""),
            "no safety `Sane`",
        ),
        (
            COUNTER.to_string(),
            counter("route = \"m.x == 1\""),
            "route `m.x == 1`",
        ),
        (
            COUNTER.to_string(),
            counter("").replace("[\"Same\"]", "[\"Forward\"]"),
            "only be checked `always`",
        ),
        (
            COUNTER.replace("ensure m.n' == s.sent + 1", ""),
            counter(""),
            "without setting `n`",
        ),
        (
            COUNTER.replace(
                "ensure m.n' == s.sent + 1",
                "ensure forall i: Int, m.n' > i",
            ),
            counter(""),
            "a quantifier",
        ),
        (
            COUNTER
                .replace(
                    "intent Send(s: Sender, m: Note)",
                    "intent Send(s: Sender, m: Note, k: Int)",
                )
                .replace("m.n' == s.sent + 1", "m.n' == k"),
            counter(""),
            "actions.Send.inputs.\"k\" is needed",
        ),
    ];
    for (intent, config, expected) in cases {
        let r = run(&intent, &config, &[]);
        assert_eq!(r.verdict, Verdict::Unsupported, "{expected}");
        let reason = r.reason.unwrap();
        assert!(reason.contains(expected), "{expected}: {reason}");
    }
    let r = run(COUNTER, &counter(""), &["Send/nothing"]);
    assert!(r
        .reason
        .unwrap()
        .contains("no operation of the model has a clause `Send/nothing`"));
}

#[test]
fn exploring_twice_gives_the_same_report() {
    let (intent, config) = example("estop");
    let json = || {
        let r = run(&intent, &config, &["ApplyControl/newer"]);
        serde_json::to_string(&r).unwrap()
    };
    assert_eq!(json(), json());
}
