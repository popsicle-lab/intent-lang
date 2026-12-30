# Copilot Instructions for intent-lang

## What This Project Is

intent-lang is a **requirements modeling language**, not a programming language. Users declare `require` / `ensure` / `invariant` conditions, never implementations. Z3 proves them or produces a counterexample; the same clauses generate acceptance tests. If a `.intent` file says "how", it is wrong.

Read `docs/lang/POSITIONING.md` before proposing a feature, and `AGENT.md` before changing code.

## Build and Test

```bash
cargo build -p intent-lang-cli                                    # target/debug/intent
cargo test --workspace                                            # everything
cargo test -p intent-lang-core --test diff                        # one test file
cargo run -p intent-lang-cli -- check examples/acceptance/transfer.intent
```

The acceptance, replay and protocol tests use `python3 -m pytest` and `go`. They skip without them unless `INTENT_REQUIRE_PYTEST=1` / `INTENT_REQUIRE_GO=1` is set, as in CI.

## Architecture

```
crates/
├── intent-lang-syntax/   # lexer (logos), recursive-descent parser, AST, state machine moves
├── intent-lang-core/     # type checker, imports and programs, VC generation, SMT encoding (Z3 in process),
│                         # diff, conditions, lifecycles, safety hints, bounded exploration (explore/)
├── intent-lang-accept/   # bindings, test generation and runners (pytest, go test, cargo test), reports, replay
└── intent-lang-cli/      # the `intent` command; protocol and sample tests
```

**Verification**: parse → resolve imports → type check → verification conditions → SMT-LIB2 → Z3 → result or counterexample.

**Encoding** (refutation): `require ∧ ensure ∧ invariant ∧ frame ⇒ invariant' ∧ safety'`; assert the negation, `unsat` means verified. `ensure` defines the state afterwards and is assumed.

`explore` does not use the solver: it executes clauses on concrete values, breadth first.

## Language Conventions

- `x'` and `after(x)` both mean the value after the operation; not allowed in `require`.
- `forall x: T, P(x)`: a comma, not `::`. `==>` is right-associative and binds loosest.
- `require … else reject`: refused, and nothing changes.
- `safety` parameters bind **by name** to intents of the same file.
- `product`, `summary`, `capability`, `given`, `expect` are contextual, not reserved.

`axiom` and `function` parse but take no part in proofs; plugin imports are not loaded.

## Rules When Changing Things

- A JSON artifact changed: update `docs/protocol/artifacts.md` (examples from `scripts/protocol-examples.py`) and rewrite the samples with `INTENT_UPDATE_SAMPLES=1 cargo test -p intent-lang-cli --test samples`. Adding a field keeps `schema_version`; removing or renaming one raises it.
- Generated test code changed: `crates/intent-lang-accept/tests/golden/` fails and writes the new output to `target/golden/`; review it before copying.
- A solver timeout or an unsupported form is "not known", never "passed" and never "impossible".
- Skills in `.agents/skills/` are used in other projects: they must not refer to this repository.
- Update `CHANGELOG.md`, and `docs/lang/SPEC.md` together with `SPEC_en.md`.

## Documentation Map

| What you need | Where to look |
|---|---|
| Commands | `examples/USAGE.md` |
| Language syntax and semantics | `docs/lang/SPEC.md`, `docs/lang/SPEC_en.md` |
| Design rationale | `docs/lang/DECISIONS.md`, `docs/rfc-*.md` |
| JSON output | `docs/protocol/artifacts.md`, `docs/protocol/samples/` |
| Working with LLMs | `docs/lang/LLM.md` |
| Design only, not implemented | `docs/architecture/`, `docs/software/`, `docs/smarthome/` |

## Conventions

Commit subjects are short and imperative; the body says why. Documentation is in Chinese, with English versions of the README, examples and language reference. Code comments and commit messages are in English.
