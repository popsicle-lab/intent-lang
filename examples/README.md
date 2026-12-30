# intent-lang examples

**English** · [简体中文](README_zh.md) · [Home](../README.md) · [Download](../docs/DOWNLOAD.md) · [Language reference](../docs/lang/SPEC_en.md)

The [food delivery example](../README.md#try-it) shows how a rule can fail even
when the example passes. Here we'll try the reverse: a rule that verifies but
rejects a transfer the bank wants to allow.

## Can I transfer my entire balance?

If I have 42 in my account, can I transfer all 42? The bank allows a balance
of zero but never a negative balance. Save this as `debit.intent`:

```intent
type Account { balance: Int }

@guardrail("Transfers")
@doc("A zero balance is allowed, but debt is not.")
goal "A transfer never overdraws the sender" { realized_by: [Debit] }

@tobe
@doc("Debit the sender only if the full amount is available.")
intent Debit(sender: Account, amount: Int) {
  modifies sender.balance
  require positive: amount > 0 else reject
  require funds: sender.balance >= amount else reject
  ensure debit: sender.balance' == sender.balance - amount
  invariant no_overdraft: sender.balance >= 0
}

example Debit "Transfer the entire balance" {
  given:  { sender.balance: 42, amount: 42 }
  expect: { sender.balance': 0 }
}
```

```sh
intent check --strict debit.intent
```

All four checks pass: the debit, both rejection branches, and the example.
Now change **only** `sender.balance >= amount` to `sender.balance > amount`
and run the same command again.

```text
V0021: example contradicts Debit/funds: (sender.balance > amount)
```

The stricter rule still prevents overdrafts, so the invariant passes. But now
the bank refuses to transfer the last unit. The example captures a promise
the invariant alone cannot express: **a full-balance transfer must succeed**.

## Try the repository examples

Run the remaining commands from the repository root with `intent` on your `PATH`.

```sh
git clone https://github.com/popsicle-lab/intent-lang.git
cd intent-lang
```

### Check the full transfer

The [transfer model](acceptance/transfer.intent) includes both accounts, checks
that they're active, and specifies how to handle rejection.

```sh
intent check --strict examples/acceptance/transfer.intent
intent testspec examples/acceptance/transfer.intent
```

Look for `TransferSafe/funds`: if the sender lacks funds, the operation must be
rejected and **both accounts must stay unchanged**. The
[acceptance walkthrough](acceptance/README_en.md) runs these rules against
Python (`pytest`), Go (`go test`), and Rust (`cargo test`) and shows how to
trace a failed assertion back to `TransferSafe/debit`.

### Find an extra debit

```sh
intent check --include-asis examples/basics/transfer.intent
```

This [intentionally faulty model](basics/transfer.intent) should exit with code 1.
`--include-asis` includes `TransferBuggy`, which debits one unit too much.
For example, transferring 1 from an account holding 1 leaves −1. The separate
`TransferPreservesTotal` theorem is **skipped**, not proved, because it
quantifies over records.

### Explore other questions

| Question | Command | What to look for |
| --- | --- | --- |
| Which billing cases are missing? | `intent coverage examples/requirements/billing.intent` | Combinations of declared dimensions, such as a frozen account and a zero amount. |
| Can a late release undo a newer stop? | `intent explore examples/explore/estop/estop.intent --without ApplyControl/newer` | Two counterexamples once the rule that refuses old requests is gone. In the 6-step one, for `StopIsNotUndone`, the release arrives last. [Walkthrough](explore/README_en.md) |
| Were the conditional rules really tested? | `intent accept run examples/acceptance/retention/retention.intent` | `exercised` for each rule in the report. Needs Python and `pytest`. [Walkthrough](acceptance/README_en.md#rules-with-a-condition) |
| Can a resolved ticket reopen? | `intent symbols examples/requirements/ticket.intent` | Under `lifecycles`, `CustomerRejectResolved` moves the ticket from `Resolved` back to `InProgress`. |
| Did every reviewed fact make it into the model? | `intent trace examples/dogfood/intent-lang.intent` | The audit matches confirmed facts to clauses in intent-lang's own model. |
| Can CI check multiple files? | `intent --format json check --strict examples/acceptance` | An `intent.check_report` with file results and program-level checks. |

These examples are independent programs. Check the indicated file or directory,
not the entire `examples/` tree: several models intentionally reuse the same names.
