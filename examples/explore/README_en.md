# Exploring what operations do together

**English** · [简体中文](README.md) · [Examples](../README.md) · [Home](../../README.md)

`intent check` proves that each operation is right on its own. Both examples here
pass it. The trouble is between operations: messages that arrive late, out of
order, or twice. `intent explore` tries every order you allow and finds the
shortest sequence that breaks a rule.

| Directory | What goes wrong | The rule that prevents it |
|---|---|---|
| [estop/](estop/) | Stop, release and stop are sent in turn; a late release undoes the newer stop | `ApplyControl/newer`, which refuses requests older than one already obeyed |
| [orders/](orders/) | Payment asks the warehouse to ship; the request arrives after the customer cancelled | `Ship/still_wanted` |

```sh
cd examples/explore/estop
intent check estop.intent
intent explore estop.intent                                # no counterexample within the bounds
intent explore estop.intent --without ApplyControl/newer   # without the rule: two counterexamples
```

The first takes 4 steps: a device that should be released stays stopped. The second
takes 6 and is the problem above: a device that should be stopped moves.

Then walk a real implementation through the counterexample. There is one in
Python, Go, and Rust, each with its binding. `ESTOP_DEMO_BUGGY=1` makes the device
obey whatever arrives last.

```sh
intent --format json explore estop.intent --without ApplyControl/newer > trace.json
ESTOP_DEMO_BUGGY=1 intent replay trace.json                      # reproduced: the rule breaks
intent replay trace.json                                         # the correct one refuses the late release at step 6
intent replay trace.json --binding rust/estop.intent.bind.toml
```

`<file>.explore.toml` says which objects exist, who starts operations, what can go
wrong with messages, and how far to search. What operations do, and what counts as
wrong, stays in the `.intent` file. Sequence numbers belong to this example's own
protocol; the tool knows nothing about them.

Finding nothing holds only for that setup. The report lists the limits reached
(`limits_hit`), the faults switched off (`faults_off`), and the operations left out
(`not_modeled`). See the [design](../../docs/rfc-bounded-exploration.md) and the
[output format](../../docs/protocol/artifacts.md), both in Chinese.
