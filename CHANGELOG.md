# Changelog

All notable changes to intent-lang are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.0] - 2027-01-01

Breaking: `--expect fail` no longer accepts tests that fail for another reason than a violated clause,
so a stub has to do nothing, not panic. A clause is `failed` only when the implementation was seen to
break it. Acceptance reports stay at `schema_version` 2; public structs of `intent-lang-accept` have
new fields.

Upgrading: a red step proven with 0.6.0 or earlier does not show why its tests failed; run it again.
Readers of the report take `failed` for a violation only with `failure.origin: violation`, and can be
changed first, as they still read old reports. Hand-written results gain `origin` only after
the new `intent` is in place: older ones refuse the field. Order and details: "从 0.6.0 升级" in
`docs/protocol/artifacts.md`.

### Added

- `failure` in every clause and source of `intent.acceptance_report`: `origin` (`violation`, `error`,
  `unknown`), the `stage` the test was in, test, message and location. Reports without it, from 0.6.0
  and earlier, do not say where their failures come from.
- Gaps `errored` and `unattributed`; `summary.tests_errored` and `gate.errored_tests`.
- External coverage says whether a failure is a violation: JUnit property `intent.violated`, or
  `origin` and `stage` in `intent.external_coverage`. Without it the clause is `unattributed`, not
  violated.
- `accept run` and `accept gen` print an `intent.error` in JSON mode when there is no result.
- `docs/protocol/samples/acceptance/origin`: one clause under every kind of failure, in Python, Go and
  Rust.

### Changed

- `--expect fail` passes when every generated test saw a clause violated. Before, a test whose set-up
  crashed counted as red.
- A test that broke leaves its clauses `blocked` even if other scenarios or bindings pass, and fails
  the gate in both modes.
- An operation that rejects a valid input is judged on the state it leaves; an error that is not the
  declared rejection is no violation, in all three adapters.
- `accept run` exits 2, not 1, when the requirements cannot be loaded.

### Fixed

- A missing field in the set-up, a crash of the operation or a failed read was reported as every
  clause being `violated`. Attribution follows what the test recorded, not the text of the message.
- A panic in one generated Go test no longer keeps the others from running.
- `accept run` removes the report of an earlier run first, so a run that stops halfway leaves none.
- `intent replay` says when the set-up failed instead of blaming step 1.

## [0.6.0] - 2026-12-31

Breaking: `intent.acceptance_report`, `intent.diff` and `intent.impact` are at `schema_version` 2.
Acceptance runs can fail that passed before: a clause whose condition never held is `unexercised`
instead of `passed`, and the added scenarios find defects the old ones could not.

### Added

- **Scenarios for conditional clauses.** `A ==> B` is true whenever `A` is false, so a test checks it
  only where `A` holds. `accept gen` now solves one scenario per way `A` can hold (each side of every
  `||`), keeping the other ways and the other clauses' conditions false where the requirements
  allow it: an implementation that ignores a condition is only visible there. States an example or
  another scenario already covers are not repeated.
- Clause status `unexercised`: every scenario passed but the condition held in none. Fails the strict
  gate, `pass-with-pending` under lenient. The reason says whether an example is missing or the
  requirements make the condition impossible or contradictory.
- `exercised` per clause and source, `clauses[].condition.branches[]`, `summary.unexercised` and
  `summary.conditions` in `intent.acceptance_report`; `conditions[]` in `intent.acceptance_manifest`.
- `intent diff` and `intent impact` accept two directories and compare them as programs: a declaration
  counts once however many files import it, and an operation moved to another file is `moved`.
- **`intent explore`**: runs the operations of the requirements in every order a configuration
  (`<file>.explore.toml`) allows, over channels that reorder, repeat, lose or hold back messages, and
  reports the shortest sequence that breaks a `safety` rule. Four verdicts, none of them "safe";
  `--without <clause>` checks that the search would notice a missing rule. Output:
  `intent.exploration`. Design: `docs/rfc-bounded-exploration.md`; examples: `examples/explore`.
- **`intent replay`**: runs a counterexample of `intent explore` step by step against an implementation
  through its acceptance binding (all three adapters), and judges the rule on the values read back.
  Reports the first step where the implementation does something else. `[environment]` in the binding
  breaks and restores connections. Output: `intent.replay`.
- Generated tests record whether a condition on the state afterwards (`x' ==> …`) held, in all three
  adapters. Such clauses used to be reported as undetermined; now they count as exercised or fail the
  strict gate as `unexercised`. Scenarios are solved for them too.
- `gap` on every clause without a verdict, on manual items, and counted in `summary.gaps`: a code for
  what is missing (`no-binding`, `not-observable`, `not-run`, `condition-unexercised`, …).
  `summary.intents_without_example` lists the gap on the requirements' side.
- `S0014`–`S0016` and `safety_concerns[]`: operations in other files or under other parameter names
  that break a `safety` rule, may break it, or modify a field it depends on without saying to what.
- `product "name" { summary: "…" capability "name": "…" }`: the product's name, summary and
  capabilities in presentation order, exported as `product` by `intent symbols`. Optional, at most one
  per program. `product`, `summary` and `capability` are not reserved words. Checks: `E0016`,
  `W0015`, `S0011`–`S0013`.
- `lifecycles[]` in `intent symbols`: a state machine per `@lifecycle` field of a type, with states,
  start and end, and transitions with their operation, condition, clause IDs and location. What the
  clauses do not tell is null with the reason.
- `@lifecycle(initial: A, terminal: B)` states where a life starts and ends.
- `intent.symbols`: `line` for every declaration and clause, `clauses[].written` (source text), goal
  `id`, `group`, `rationale`, `measure` and `realizers[]` (what each `realized_by` name refers to),
  `theorems[]`, `axioms[]`, and the values of examples.
- `@id("…")` on a goal: its identity when the name is reworded. Unique across the program (`E0014`);
  `intent diff` pairs goals by it.
- `docs/protocol/samples`: real output of every kind of verdict for downstream parsers, with the
  command that produces each, checked by a test.
- `intent diff` groups changed operations by goal with its `@capability` / `@guardrail`, and reports
  changes to `else reject` and to the `modifies` frame.
- `examples/acceptance/retention`: conditional rules with one example, implemented in Python, Go and
  Rust.

### Changed

- **`intent diff` decides the direction of a change with the solver**, separately for the
  precondition (`tighter`, `looser`) and the postcondition (`stronger`, `weaker`), or `mixed`,
  `equivalent`, `undetermined` with the reason. Each direction and each clause comes with an example.
  This replaces `classification`, which compared clause texts and called most changes `reshaped`.
- `summary.potentially_breaking` counts what was removed, loosened, promises less or cannot be
  determined; it no longer counts every modification.
- `intent impact` leaves out goals whose operations were only reworded.
- `old_file` / `new_file` are `old` / `new` in `intent.diff` and `intent.impact`.

### Removed

- **`intent-lang-visualizer`**: the command, the library, and its HTML, Mermaid and DOT output. The data
  behind them comes from `intent symbols`, `intent check` and `intent coverage`; the diagrams have no
  replacement here. Published versions stay on crates.io. Migration: `docs/visualizer-retirement.md`.
- `intent_lang_syntax::structure`: the state machine types and functions only the visualizer used. Use
  `intent_lang_core::lifecycle`.

### Fixed

- The CLI builds outside a git repository, as `cargo install intent-lang-cli` does. The version string
  needed a commit at compile time.
- Two enums of one program may share a variant name. Any use of it was an undefined variable
  (`E0003`), in one file or across imports, and bindings would have received the internal
  `Enum__Variant` name.
- Clauses of an intent under `[manual.X]` report the reason given there, not a missing binding.
- Lifecycle checks work per field of a type. Two types sharing an enum were one state machine, so a
  state reached by one counted as reached by the other.
- Sources written as `x != A` or `!(…)` are read as the states they leave, not as no source.
- Acceptance tests check an `invariant` written without primes against the state after the operation.
  They read the initial state, which the test itself had chosen, so the check could not fail.
- A goal's `realized_by` changes are labelled `realized_by`, not `invariant`.
- The same program always yields the same solver query, whatever order its struct fields hash in.

## [0.5.0] - 2026-12-08

Breaking: SMT constants are named by their quoted path (`|o.pay|`, `|o.pay'|`) instead of
`o_pay` / `o_pay_prime`, as `--show-smt` shows. In `intent.check_report`, example results are named
`<Intent> "<title>"` without the `example ` prefix, and `structure.self_contradictory_intents` is
renamed `intents_with_conflicting_next_states` (it only ever held `S0007` findings; `V0020` is a
result `status`).

### Added

- `S0010`: an intent parameter of a type a `safety` speaks about, under a name the safety does not
  bind, is state the rule never constrains. Reported per parameter, warning by default and error
  under `--strict`.
- `files[].results[].counterexample` in `intent.check_report`: the model of a failed intent or
  theorem as `{path, pre, post}` per state path.

### Fixed

- An `invariant` or `safety` rule that compares a path before and after (`u.points' > u.points`) is
  no longer assumed of the pre-state with its primes removed. That made the intent
  `self-contradictory` and failed its examples; it is now only proved.
- Two state paths no longer share an SMT constant when they flatten alike (`x.a_b` and `x_a.b`, the
  field `s.stock_prime` and `s.stock'`), which reported correct intents self-contradictory and
  correct examples failed.
- Examples are checked against the `safety` rules governing their intent, and invariants against
  the post-state.
- Counterexamples show the post-state (`o.pay = 0 → -1`) and field names with underscores as
  written (`o.original_price`, not `o.original.price`).
- A theorem the verifier skips turns the summary to ⚠️ and fails `--strict`.
- Text output no longer prints `example example`.

## [0.4.0] - 2026-12-07

Breaking: bindings name an adapter from three, `intent.acceptance_report` replaces `binding` /
`adapter` with `sources[]`, and manifests move to `<out>/<binding name>/`. Python bindings written
for 0.3 keep their syntax; `error_type` without `reject_signal = "raises"`, silently ignored before,
is now an error.

### Added

- **Acceptance adapters `go-test` and `rust-cargo`** next to `python-pytest`. What is tested (cases,
  inputs, which clause each assertion checks, manual items) is decided once; an adapter only writes
  and runs it, so reports of two adapters over one intent file compare clause by clause. `go-test`
  writes `<binding>_acceptance_test.go` into the package `meta.target` names and runs `go test -json`;
  `rust-cargo` writes `tests/<binding>_acceptance.rs` into the crate `meta.target` names and runs
  `cargo test --test`. Intent `Int` is `int64` / `i64` in both.
- **Reject signals per adapter**: `reject_signal = "err:<pattern>"` (Rust: the call returns
  `Err(<pattern>)`) and `"errors_is:<target>"` (Go: `errors.Is(err, <target>)`), besides `raises` and
  `returns_error:` for Python.
- **`[fixture]` in bindings**: `setup` runs at the start of every generated test and is `{world}` in
  every template; `teardown` runs at the end, also after a failed assertion; `async = true` makes
  the test body asynchronous (Python `asyncio.run`, Rust `#[tokio::test]`).
- **`[enums.<Enum>] variant = "<template with {variant}>"`**: how an enum value is written; required
  by `go-test` and `rust-cargo`, optional for Python (default: the variant name as a string).
- **`meta.name`**: the binding's name in reports (default: the binding file name).
- `intent accept check`: `B0007` for a form the adapter cannot generate (another adapter's
  `reject_signal`, an async fixture under `go-test`); `{world}` is a known placeholder only with a
  fixture; `enums.X` naming no enum is `B0002`.
- **One report over several bindings** (R5 item 4): `accept run` and `accept gen` take `--binding`
  repeatedly; `intent.acceptance_report` merges every binding's results by clause. A clause failing
  in any binding fails; a clause passed in one binding and manual in another is covered.
- **External coverage** (R13): `accept run --coverage <file>` (repeatable) merges results of
  hand-written tests tagged with clause IDs: JUnit XML with `<property name="intent" value="…"/>` per
  test case, or `intent.external_coverage` JSON. A tag naming no clause is `B0008`, reported by
  `accept check --coverage` and stopping `accept run` with exit code 2.
- **`accept run --expect fail`**: the red step of writing tests before the implementation. The gate
  passes when at least one generated test ran and none passed; otherwise it fails and
  `gate.unexpected_passes` names the tests that already pass. `gate` gains `expect`.
- Regression fixtures: `examples/acceptance/go` and `examples/acceptance/rust` implement the same
  transfer as `bank_demo.py`, each with the defect `BANK_DEMO_BUGGY=1`; all three adapters must reach
  the same verdict on every clause with and without it.

### Changed

- `intent.acceptance_report`: `binding` and `adapter` are replaced by `sources[]` (bindings with their
  adapter, tests run, machine clauses and manual items; external coverage files); every clause lists
  `sources[]` with each source's verdict; `summary` gains `blocked` and `skipped`; a clause claimed
  only by skipped external tests is `skipped`, which fails the strict gate.
- Each binding's manifest (and the Python test file) is written to `<out>/<binding name>/`.
- Python failure messages drop pytest's `AssertionError: ` prefix, so every adapter reports the same
  `detail`.
- `intent.acceptance_manifest` gains `binding_name` and `test_file`.
- A clause that can be translated but ends up in no generated test (every case of it failed to
  render) is a manual item instead of disappearing from the report.
- Binding template placeholders next to target-language braces (`Account { owner: {owner} }`) are
  now recognised by `intent accept check`.

## [0.3.3] - 2026-12-04

### Added

- Release 加 linux/arm64 二进制 `intent-linux-aarch64`（GitHub 托管的 `ubuntu-24.04-arm` 构建），供 arm64 Linux 容器使用（例如 Mac 上的 Dagger Engine）。语言与命令行行为不变。

## [0.3.2] - 2026-11-30

### Changed

- **Strict comparisons get two reject tests.** A violated `a > b` (or `a < b`) is now tested as both
  `a == b` and the reversed inequality. Found by acceptance against a real domain replica: an injected
  defect accepting older snapshots passed, because `incoming > local` was only tested with equal
  versions.

## [0.3.1] - 2026-11-30

Found by running executable acceptance against a real service (a catalog with a PostgreSQL
database): an injected defect — a "fixed" SKU policy accepting several legal domains — passed,
because each `else reject` require produced a single reject test.

### Changed

- **One reject test per way a rule can fail.** Besides the plain negation, every
  `require … else reject` now yields a case per atomic condition violated while the rest of the
  expression holds (through `&&`, `||`, `==>` and parentheses), deduplicated by witness values,
  at most 9 per require. `(p == Fixed && n == 1) || (p == Global && n >= 1)` now tests
  "fixed, none", "fixed, several" and "global, none". Extra scenarios are named
  `violates <clause> case <n>`; `intent.acceptance_manifest` gains these tests.

### Fixed

- `intent accept run --out <relative path>` ran pytest inside the output directory with the
  relative path, so pytest looked for `<out>/<out>/test_acceptance.py` and the run failed as an
  infrastructure error.
- Generated tests put only the requirements file's directory on `sys.path`; wiring kept next to
  the binding (the usual layout when requirements and code live in different trees) could not be
  imported. The binding file's directory now comes first, then the requirements file's.

## [0.3.0] - 2026-11-30

Breaking: the JSON output of every command changed (see `docs/protocol/artifacts.md`), and
`intent check --strict` now fails on structural findings that 0.2.0 did not report. Files
that verified under 0.2.0 can report `error` where 0.2.0 gave a verdict without basis.

### Added

- **Multi-file programs** — `import "<path>" [as alias]` now loads the file: its `type`, `enum`
  and `function` declarations enter the importing file (transitively; intents, goals, examples,
  safeties are never imported). Names keep their spelling unless they collide; collisions need
  `alias.Name`. Enum variants with the same name in two enums are resolved by the type on the
  other side of `==` / `!=`, the `example` path or the function parameter, else `E0013` asks for
  `alias.Variant` / `Enum.Variant`. New diagnostics `E0010` (cannot load), `E0011` (cycle),
  `E0012` (unknown qualified name), `E0013` (ambiguous), `E0014` (duplicate declaration — also
  fixes duplicate `enum`s in one file being accepted silently).
- **`intent check <dir>`** — every `.intent` file under a directory is one program: files are
  checked as their own scope, then goal claims (`S0001`), `realized_by` resolution (`W0010`,
  error under `--strict`), goals with no realizer (`S0009`), program-wide rule-name uniqueness
  (`E0014`) and lifecycles merged across files (`S0003`–`S0008`) are checked over the program.
  On a 33-file corpus this removes 796 false `W0010` and 756 false `S0001`.
- **`intent symbols <file|dir>`** — declarations as written with imports resolved to their
  declaring file, clause IDs, annotations and `@concept`; downstream tools read it instead of
  linking the parser.
- **`intent accept check`** — static validation of a binding: dead `ops` / `types` / `state`
  entries, unknown template placeholders, intents with neither an `ops` nor a `manual` entry
  (`B0001`–`B0006`). `accept gen` / `run` run it first and refuse a binding with errors.
  `[manual.X] reason = "…"` records deliberate manual acceptance.
- **Annotation checks** — every declaration except `import` keeps its annotations;
  `W0013` unknown name (`--allow-annotation <name>` registers project names), `W0014`
  misplaced, `E0015` `@asis` together with `@tobe`; `@concept("<id>")` on `type` / `enum`.
- **Structural gate in `intent check`** — `S0001`–`S0008` (unclaimed intent/safety, missing
  example, lifecycle creation edge, unreachable / trapped states, multiple entry points,
  self-contradictory transitions) move from the visualizer into the core; `--strict` upgrades
  the ambiguous ones to errors; `@lifecycle` declares which enums are lifecycles.
- **`intent trace`** — audits a `.intent` against the `facts.md` it was translated from:
  confirmed facts that never became a clause, dangling or unconfirmed `fact_id` references;
  `deferred` status for reviewed-but-undecided facts.
- **Business process flowchart** — new `intent-lang-visualizer --type flowchart`
  renders a Mermaid `flowchart TD` from the same faithful transition data as the
  state machine: operations become process boxes, states with ≥2 outgoing
  operations become decision diamonds, and start/terminal are capsules. Included
  in `--all` output (`flowchart.mmd`) and as a "业务流程图" tab in the interactive
  HTML. GUIDE updated.
- **Structural contradiction detection (V0020) in the visualizer** — the derived
  state machine now flags intents that *unconditionally* assert two or more
  distinct next-states at once (the same signal the verifier reports as
  `V0020 SELF-CONTRADICTORY`), mirroring a real requirement conflict rather than
  resolving it. Surfaced as ⚠ edge markers + a note on the state-machine diagram,
  a conflict table beneath it, a red banner in the interactive HTML, and a
  non-zero exit from `--check-states`. Implication-guarded case splits
  (`cond ==> status' == A` / `!cond ==> status' == B`) are not flagged.
- **Skills** — `extract-facts` (legacy code → atomized `facts.md`), self-contained
  `write-intent` / `extract-facts` for use outside this repository, PRD + facts convergence on
  one `.intent` file; `write-intent` covers multi-file programs; `implement-testspec` runs
  `intent accept check` before generating.
- **Docs and examples** — RFC for translation fidelity evaluation
  (`docs/rfc-intent-translation-rubric.md`), RFC for fact extraction, PLC4X `@asis` baseline and
  the intent-lang dogfood facts/intent.
- `intent --version` includes the source commit, e.g. `intent 0.3.0 (4f5b838)`.

### Changed

- **Artifact protocol** — every JSON artifact starts with `kind`, `schema_version` and `tool`;
  `intent check` emits `intent.check_report` (one envelope for file and program mode, results
  carry `lifecycle: tobe|asis|current`, diagnostics carry `file` and `notes`); testspec is
  `intent.testspec`; explain's subject kind is `subject_kind`; JSON-mode failures are an
  `intent.error` artifact on stdout. `docs/protocol/artifacts.md` is generated from real output
  and checked field by field in `crates/intent-lang-cli/tests/protocol.rs`.
- **Interactive visualization** — one business-first page (state machine → goal traceability →
  safety rules → coverage → annotated source) with a detail panel, pan/zoom and real-lexer
  source highlighting; creation edges carry the creating intent.
- **`write-intent` skill — "translate, don't self-repair"** — quality rule 6 now
  requires faithfully encoding conflicting/parallel statements from the source
  (both `ensure`s side by side) so `intent check` surfaces `V0020` / `V0021`,
  instead of silently picking one resolution; the contradiction is left for the
  stakeholder to decide.

### Fixed

- **Dropped SMT assertions** — Z3 silently dropped assertions it could not parse and answered
  anyway; the verifier now compares written against ingested assertions and reports `error`
  instead of a verdict.
- **Vacuous `safety` invariants** — unprimed safety invariants were assumed and negated as the
  goal at once; they are now proved on the post-state and only applied to intents whose
  parameters they can reach.
- **Negative literals in `example`** were rejected.
- **`example` blamed the wrong clause** when it changed a field outside the frame; it is now
  attributed to `<Intent>/frame` with the field named.
- **Vacuity check** — a Z3 `unknown` on the satisfiability query no longer yields `verified`.

## [0.2.0] - 2026-07-15

### Added

- **State-machine visualization + liveness checks** — `intent-lang-visualizer`
  derives a lifecycle state machine from `require pre-state → ensure post-state`
  clauses (replacing the noisy N×N intent graph in `--all` output); a new
  `--check-states` flag runs structural liveness analysis (unreachable states,
  stuck states, states that cannot reach a terminal) and exits non-zero on
  findings.
- **Visualization annotations** — non-verified authoring hints consumed by
  `intent-lang-visualizer`: `@capability("group")` / `@guardrail("group")` on
  `goal`s drive theme-clustered subgraphs (capability vs. guardrail coloring,
  cross-topic-shared and unclaimed blocks), and `@doc("...")` on `intent`s /
  `goal`s renders a legend table beneath the Goal Graph and State Machine plus
  hover tooltips in the interactive HTML. Grammar, SPEC §6.7.1 and the visualizer
  GUIDE updated; files without the annotations fall back to the flat layout.

- **Vacuity check (V0020)** — a "verified" intent now additionally requires its own
  clause set to be satisfiable; self-contradictory intents (e.g. `require amount > 0`
  together with `require amount < 0`) report `self-contradictory` instead of a vacuous
  green (rfc-modeling-integrity D1).
- **Clause labels & stable IDs** — `ensure debit: ...` optional labels; IDs are
  name-first (`TransferSafe/debit`) with positional fallback (`TransferSafe/ensure[0]`).
  Duplicate labels are `E0006`; unlabeled business-rule clauses get an `H0001` hint (D4).
- **`modifies` clause + frame semantics** — state outside the frame is provably
  unchanged (`x' == x` assumed and asserted in acceptance tests); frame inferred from
  primed ensure paths when omitted; `modifies *` opts out; primed ensure paths must be
  within an explicit `modifies` (`E0007`) (D2).
- **`require ... else reject`** — business-rule requires: violation must observably
  reject the operation and leave all state unchanged. Each marked clause emits an extra
  reject-branch VC and a generated negative test (D3).
- **`example` blocks** — specification by example: `intent check` substitutes the
  author's concrete values into every clause via Z3 (`V0021` pinpoints the contradicted
  clause); examples also become the first generated pytest cases (D5).
- **Executability classification** — every clause is statically classified
  machine / manual (quantifiers → manual until `state` semantics land); typecheck warns
  with `W0011`; testspec rows now carry `clause_ids` and `executability` (D7).
- **Z3 witness solving** — happy / negative / boundary test inputs solved from the
  same SMT encoding used for consistency checking (`witness` module, D8).
- **`intent-lang-accept` crate + `intent accept gen/run`** — the executable acceptance
  pipeline: `.intent.bind.toml` binding format, deterministic pytest codegen, JUnit
  merge back onto clause IDs, goal rollup via `realized_by`, `intent.acceptance_report`
  artifact, strict/lenient CI gate (rfc-executable-acceptance M-A1).
- **Acceptance demo** — `examples/acceptance/`: bank transfer intent + hand-written
  binding + ~50-line Python demo with a seedable bug (`BANK_DEMO_BUGGY=1`); the report
  attributes the failure to the specific `TransferSafe/debit` clause with exit code 1.
- **Agent Skills for the LLM workflow (M-A2)** — `.agents/skills/write-intent`
  (natural-language requirements → `.intent` with the `intent check` counterexample
  loop) and `.agents/skills/implement-testspec` (testspec → binding draft →
  `intent accept gen/run` → clause-level triage). Each skill declares an
  anti-collusion boundary: they must run in separate sessions and may not touch the
  other side's artifacts (rfc-executable-acceptance M-A2, realized as skills instead
  of an `intent bind` built-in).

## [0.1.3] - 2026-06-12

### Changed

- **Crate names** — all published crates now use the `intent-lang-*` prefix:
  - `intent-lang-syntax`, `intent-lang-core`, `intent-lang-visualizer`, `intent-lang-cli`
- **Library crate names** — `intent_lang_syntax`, `intent_lang_core`, `intent_lang_visualizer`
- **Visualizer binary** — renamed to `intent-lang-visualizer` (CLI binary remains `intent`)

### Deprecated

- Crates.io packages `intent-syntax`, `intent-core`, and `intent-visualizer` (v0.1.2) are superseded by the `intent-lang-*` names.

## [0.1.2] - 2026-06-12

### Added

- **`intent-lang-visualizer` library** — publishable crate with `render`, `render_mermaid`, `render_mermaid_raw`, and graph builders for Rust integrations.
- **Crates.io publishing** — workspace crates `intent-lang-syntax`, `intent-lang-core`, `intent-lang-visualizer`, and `intent-lang-cli` with shared metadata.
- **CLI `--format mermaid-raw`** — Mermaid diagram body without Markdown fences.

### Changed

- `intent-lang-visualizer` refactored: logic moved from binary-only `main.rs` into `lib.rs` public API.

## [0.1.1] - 2026-06-12

### Changed

- **Bundled Z3**: `intent check` now uses in-process Z3 via the `z3` crate (`vendored` feature). Release binaries no longer require a separate Z3 installation.
- **Release artifacts**: macOS x86_64 is built via cross-compilation on `macos-latest` (no `macos-13` runner).

### Notes

- **Building from source** requires [CMake](https://cmake.org/) and a C++ toolchain (Z3 is compiled and linked statically at build time).

## [0.1.0] - 2026-06-12

First public release — requirements modeling DSL with Z3-backed consistency checking.

### Added

- **Core language**: `type`, `enum`, `safety`, `intent`, `theorem`, `goal`, `coverage`
- **Lifecycle annotations**: `@tobe` (target state) and `@asis` (legacy behavior)
- **CLI** (`intent` binary):
  - `check` — parse, type-check, and verify with Z3
  - `parse` — dump AST
  - `coverage` — completeness dimension analysis
  - `testspec` — emit test scenario specifications
  - `diff` / `impact` — change classification and impact analysis
  - `explain` — plain-English rendering of intents
  - `--format json` on supported commands
- **Examples**: basics, smarthome, requirements (billing, access-control)
- **Docs**: language spec, positioning, IDD software guide, RFCs
- **Editor support**: TextMate grammar (`tools/grammar/intent.tmLanguage.json`)

### Notes

- **Runtime dependency**: v0.1.0 required [Z3](https://github.com/Z3Prover/z3) on `PATH` (removed in v0.1.1).
- **Scope**: v0.1.0 verifies requirement consistency, not implementation correctness.

[0.1.1]: https://github.com/popsicle-lab/intent-lang/releases/tag/v0.1.1
[0.1.0]: https://github.com/popsicle-lab/intent-lang/releases/tag/v0.1.0
