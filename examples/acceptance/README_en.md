# One transfer, three implementations

**English** · [简体中文](README.md) · [Examples](../README.md) · [Download](../../docs/DOWNLOAD.md)

`intent check` verifies the requirements. `intent accept` tests real code against
them. This demo uses one [transfer model](transfer.intent) and three bindings.
Each binding tells the CLI how to construct accounts, call the operation, read
balances, and recognize a rejected transfer.

| Language and runner | Adapter | Binding | Implementation | Rejection |
| --- | --- | --- | --- | --- |
| Python 3 with `pytest` | `python-pytest` | [Python binding](transfer.intent.bind.toml) | [bank_demo.py](bank_demo.py) | Raises `TransferError` |
| Go with `go test` | `go-test` | [Go binding](go/transfer.intent.bind.toml) | [bank.go](go/bank.go) | `errors.Is(err, ErrRejected)` |
| Rust with `cargo test` | `rust-cargo` | [Rust binding](rust/transfer.intent.bind.toml) | [lib.rs](rust/src/lib.rs) | Returns `Err(TransferError::...)` |

## Check the model and binding

Start in the repository root. Run the rest of this guide from `examples/acceptance`.

```sh
cd examples/acceptance
intent check --strict transfer.intent
intent accept check --strict transfer.intent
```

The first command checks the transfer, its rejection branches, and two examples:
a transfer of 300 and a full-balance transfer of 42. The second validates the
default binding, `transfer.intent.bind.toml`, without running application code.

## Run one implementation

Install only the toolchain for the implementation you choose. `intent accept run`
generates the tests, executes them, and groups results by clause ID.

**Python** (the default binding in this directory)

```sh
intent accept run transfer.intent
```

**Go**

```sh
intent accept run transfer.intent --binding go/transfer.intent.bind.toml
```

**Rust**

```sh
intent accept run transfer.intent --binding rust/transfer.intent.bind.toml
```

Each run should report **9 passed** and `gate[strict] = pass` (exit code 0).
To inspect generated tests without running them, replace `run` with `gen`.

## Catch a one-unit overcharge

All three implementations include a switch that makes the sender pay one unit
too much. In a POSIX shell, try it with the Python binding:

```sh
BANK_DEMO_BUGGY=1 intent accept run transfer.intent
```

Expect exit code 1. The report attributes the failure to `TransferSafe/debit`
and the expected balances in both examples. Later assertions in the same tests
never execute, so `credit`, `no_overdraft`, and `frame` are `blocked`, not
`passed`. Use the Go or Rust `--binding` above to reproduce the same verdicts.

## Rules with a condition

A rule `A ==> B` is true whenever `A` is false, so a test checks it only where
`A` holds. [retention/](retention/) has three such rules and a single example,
again with Python, Go, and Rust implementations and bindings:

```sh
cd retention
intent accept run retention.intent
RETENTION_DEMO_BUGGY=1 intent accept run retention.intent
```

The generator makes one scenario for each way a condition can hold (each side
of an `||`). The defect deletes pinned and failed backups too, so
`Reclaim/kept` and `Reclaim/failed_kept` fail. A rule whose condition held in
no scenario is `unexercised` and fails the strict gate: add an `example` in
which it holds, or fix the requirement if the report says it never can.

## A failed test is not always a broken rule

A test can fail because its data was not built, the operation crashed, or the
state could not be read. None of these shows wrong behavior. The report marks a
clause `failed` only when a violation was observed; otherwise it is `blocked`,
and `failure.stage` says where the test broke. The
[samples](../../docs/protocol/samples/README.md) have one clause under every
kind of failure, in all three languages:

```sh
cd docs/protocol/samples/acceptance/origin          # from the repository root
SEATS_DEMO=wrong intent accept run seats.intent       # one seat too many: violated
SEATS_DEMO=construct intent accept run seats.intent   # a field is missing: no verdict
SEATS_DEMO=noop intent accept run seats.intent --expect fail   # red step, stub does nothing
```

## Run all three together

With all three toolchains installed, repeat `--binding` to combine results in a
single report. Include Python explicitly when listing bindings.

```sh
intent accept run transfer.intent \
  --binding transfer.intent.bind.toml \
  --binding go/transfer.intent.bind.toml \
  --binding rust/transfer.intent.bind.toml
```

The report still has nine clause IDs, not 27. A failure in any implementation
fails the clause. To include results from hand-written tests, pass `--coverage`
with a clause-tagged JUnit XML or `intent.external_coverage` JSON file.

## Where the results go

| File | Contents |
| --- | --- |
| `intent-accept/acceptance_report.json` | Merged `intent.acceptance_report` with clause verdicts and the gate result |
| `intent-accept/<name>/acceptance_manifest.json` | Tests mapped to clause IDs for `python`, `go`, or `rust`, from `meta.name` |
| `intent-accept/python/test_acceptance.py` | Generated pytest tests |
| `go/transfer_intent_acceptance_test.go` | Generated tests in the Go package |
| `rust/tests/transfer_intent_acceptance.rs` | Generated Rust integration tests |

`--out` changes the `intent-accept/` directory. Go and Rust tests still go into
their target package or crate. To change the mapping, edit the binding, not the
generated tests. See the [report schema](../../docs/protocol/artifacts.md) for the JSON fields.
