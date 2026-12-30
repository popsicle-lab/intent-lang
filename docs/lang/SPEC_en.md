# intent-lang language specification

**English** · [简体中文](SPEC.md) · [Home](../../README.md) · [Download](../DOWNLOAD.md) · [Examples](../../examples/README.md)

This is the English edition of the [language specification](SPEC.md). Section
numbers, grammar productions, and diagnostic codes correspond to the Chinese edition.

[Intents](#3-intent-declarations) · [Safety](#4-safety-rules) · [Verdicts](#69-verification-results) · [Modules](#8-modules) · [Expressions](#9-expressions) · [SMT encoding](#10-smt-encoding)

Syntax examples can be fragments. An ellipsis (`...`) stands for omitted material.
For complete, runnable programs, start with the [examples guide](../../examples/README.md).

## 1. Program structure

```ebnf
program     ::= declaration*
declaration ::= import_decl | type_decl | enum_decl | function_decl
              | intent_decl | safety_decl | theorem_decl | axiom_decl
              | goal_decl | coverage_decl | example_decl
```

## 2. Type system

### 2.1 Built-in types

| Type | Meaning | Examples |
| --- | --- | --- |
| `Int` | Arbitrary-precision integer | `42`, `-1` |
| `Bool` | Boolean | `true`, `false` |
| `String` | String | `"hello"` |
| `Seq<T>` | Ordered sequence | `Seq<Int>` |
| `Set<T>` | Unordered set | `Set<String>` |

### 2.2 Records

```intent
type Account {
  balance: Int
  owner: String
  active: Bool
}
```

```ebnf
type_decl   ::= "type" IDENT type_params? "{" field_list "}"
type_params ::= "<" IDENT ("," IDENT)* ">"
field_list  ::= (IDENT ":" type_expr)*
```

### 2.3 Enumerations

```intent
enum Role { Admin, Editor, Viewer }
```

```ebnf
enum_decl ::= annotation* "enum" IDENT "{" IDENT ("," IDENT)* "}"
```

Mark an enum with `@lifecycle` to enable structural checks on its state machine
(Section 6.7.2).

### 2.4 Generics

```intent
type Pair<A, B> {
  first: A
  second: B
}
```

## 3. Intent declarations

An `intent` specifies the conditions an operation must satisfy. It has no
implementation body.

```intent
intent TransferSafe(sender: Account, receiver: Account, amount: Int) {
  modifies sender.balance, receiver.balance

  require positive: amount > 0 else reject
  require funds:    sender.balance >= amount else reject
  ensure debit:  sender.balance' == sender.balance - amount
  ensure credit: receiver.balance' == receiver.balance + amount
  invariant no_overdraft: sender.balance' >= 0
}
```

```ebnf
intent_decl ::= annotation* "intent" IDENT "(" param_list ")" "{" intent_item* "}"
intent_item ::= modifies_clause | clause
modifies_clause ::= "modifies" ("*" | path ("," path)*)
clause      ::= "require" (IDENT ":")? expr ("else" "reject")?
              | ("ensure" | "invariant") (IDENT ":")? expr
path        ::= IDENT ("." IDENT)*
```

### Semantics

| Clause | Meaning | When it applies |
| --- | --- | --- |
| `require P` | Caller precondition. The model leaves behavior unspecified if it is false. | Before the operation |
| `require P else reject` | Business rule. A violation must cause an observable rejection with **all state unchanged**. | Before the operation |
| `ensure Q` | Postcondition defining the outcome | After the operation |
| `invariant I` | Property the operation must preserve | Before and after the operation |

**Verification condition (VC).** In schematic form, including applicable safety
rules among the invariants:

```text
(all requires AND all ensures AND pre-state invariants AND frame)
    implies post-state invariants
```

The verifier **assumes** the postconditions in `ensure` because they describe
the proposed operation. It must **prove** the resulting invariants and safety
rules. It does not prove that an implementation performs the operation.

**Proof obligation for an invariant.** If the expression contains no primes,
the verifier primes its state fields when constructing the post-state goal.
For example, `invariant a.balance >= 0` requires `a.balance' >= 0` after the
operation. If any part of the expression already has a prime, the verifier uses
the expression as written. Priming both sides of `a.balance' >= a.balance`
would turn a comparison across states into a tautology. Scalar parameters such
as `amount` and enum variants such as `Active` are not state fields and are
never automatically primed.

**Pre-state assumption for an invariant.** Normally the verifier removes all
primes to obtain the pre-state form. For `invariant a.balance' >= 0`, it
assumes `a.balance >= 0`. If a path occurs both with and without a prime, as in
`u.points' > u.points` or `u.points' >= u.points + 1`, the expression relates
two states. It has no pre-state form and is **only a proof obligation**.
Stripping the prime would make the assumption `u.points > u.points` impossible
and incorrectly classify the intent as `self-contradictory`. The same rules
apply to `safety` and to rejection branches.

**Vacuity check (`V0020`).** The verifier separately checks whether the
assumptions are satisfiable. If an intent requires both `amount > 0` and
`amount < 0`, no input can exercise it. A proof under those assumptions would
be vacuous, so the result is `self-contradictory`, not `verified`.

### Clause labels (D4)

In `ensure debit: ...`, the optional label `debit` gives the clause the stable
ID `TransferSafe/debit`. An unlabeled clause uses its position, for example
`TransferSafe/ensure[0]`. Labels must be unique within an intent (`E0006`).
Test specifications, acceptance reports, and diffs use these IDs.

### `modifies` and frame semantics (D2)

The frame identifies the state paths the operation may change.

- `modifies a.b, c.d` allows only those paths to change. Every primed path in
  an `ensure` must be listed (`E0007`).
- If `modifies` is absent, the frame consists of the primed paths in `ensure`
  clauses. A primed path in an `invariant` is a proof obligation, not permission
  to modify that path.
- Observable state outside the frame stays unchanged. The verifier assumes
  `x' == x` for those paths, and acceptance tests assert equality.
- `modifies *` disables the frame guarantee. Use it only if any state may change.

### `else reject` (D3)

`require P else reject` specifies the business outcome of a violation. The
operation must reject the request and leave state unchanged. The binding
specifies how to observe rejection, for example through an exception or an
error value.

Each marked precondition adds a VC named `Intent/label (reject branch)`. It
assumes `P` is false, the other preconditions hold, and the frame is empty.
The result must respect the invariants and applicable safety rules. Acceptance
tests check both rejection and the absence of state changes.

### Primed variables

`x'` denotes the value of `x` after the operation. `after(x)` is an equivalent
spelling. For example, these two clauses express the same condition:

```intent
ensure sender.balance' == sender.balance - amount
ensure after(sender.balance) == sender.balance - amount
```

- Within an intent, post-state references are allowed in `ensure` and
  `invariant`, not `require`.
- `x'` has the same type as `x`.
- Field paths support both forms: `account.balance'` and `after(account.balance)`.
- The parser translates `after(...)` into the primed form in the syntax tree.

## 4. Safety rules

A `safety` declaration states invariants shared by matching intents in the same
scope. The verifier adds them to those intents' verification conditions.

```intent
safety HomeSafety(home: Home) {
  invariant !home.occupied ==> home.frontDoor.locked
  invariant home.frontDoor.open ==> !home.frontDoor.locked
}
```

```ebnf
safety_decl ::= "safety" IDENT "(" param_list ")" "{" invariant_clause* "}"
```

### Binding by parameter name

Safety parameters are free symbols matched **by name and type**, not universally
quantified variables. `HomeSafety(home: Home)` constrains `home`. The rule
applies to an intent declaring `home: Home`, but not to `intent Foo(h: Home)`.
An intent cannot supply a frame for state it has no access to. Applying a rule
to such state would produce meaningless counterexamples.

Use the same name for each state parameter throughout a file. `intent check`
reports `S0010` for each parameter whose type occurs in a safety rule but whose
name matches none of that rule's parameters of that type. This is a warning by
default and an error under `--strict`.

The diagnostic also covers partial matches: `safety Limit(a: Account)` applies
to `Transfer(a: Account, b: Account)` but leaves `b` unconstrained. If a name
matches and the rule is missing only because the intent lacks another required
parameter, the checker does not report a naming problem.

### 4.1 Operations a rule is not attached to

A rule is attached only to intents of its own file that use its parameter names.
Operations in other files, or with other names, change the same kind of object
without being covered by the proof. `intent check` reports on them separately,
matching objects by the declared **type** of a parameter and changes by
`modifies`:

- An operation that modifies no field the rule mentions is never reported.
- The solver judges the rule with the operation's parameters filled in. If it is
  kept, nothing is reported. `S0015` means that from some state every allowed
  outcome breaks it; `S0016` that some outcome does.
- `S0014` applies where the rule is proved but the operation may change a field
  it depends on without saying to what. Clearing a device shadow may also clear
  an emergency stop: the rule "stopped implies still" survives, the stop does not.
- If the rule also mentions an object the operation does not have, it cannot be
  judged. This is recorded only as a `safety_concerns` entry in the JSON output.
- `@asis` operations are not judged.

### 4.2 Between operations: bounded exploration

A safety rule is proved one operation at a time: it held before, so it holds
after. Trouble caused by messages that arrive late, reordered, or twice is in no
single operation. `intent explore <file>` runs the operations and messages in
every order that `<file>.explore.toml` allows and reports the shortest sequence
that breaks a rule. There is no new syntax: a message is a parameter. The sending
operation describes it with `ensure m.x' == ...`; the receiving one reads it.
See `docs/rfc-bounded-exploration.md` and `examples/explore/`.

A rule that need only hold while no message is under way is still written as a
`safety` and listed as `quiescent` in the configuration. Give it a combination of
parameters no single operation has, or `intent check` will require every
operation to keep it.

---

## 5. Theorems

A theorem states a property for the SMT solver to prove.

```intent
theorem TransferPreservesTotal {
  forall s: Account, r: Account, a: Int,
    TransferSafe(s, r, a) ==>
      s.balance' + r.balance' == s.balance + r.balance
}
```

```ebnf
theorem_decl ::= "theorem" IDENT "{" expr "}"
```

The current encoder skips theorems with record-typed quantifiers, including
this syntax example. A skipped theorem has not been proved (Section 6.9).

## 6. Axioms

An axiom expresses domain knowledge intended to be assumed without proof.

> **Implementation limit:** The 0.5.0 CLI parses and type-checks `axiom`
> declarations but does not add them to verification conditions. Do not rely
> on an axiom to establish a result. Inspect the actual assumptions with
> `intent check --show-smt`.

```intent
axiom temp_monotonic {
  forall t: Thermostat,
    t.mode == Heat && t.target > t.temperature ==>
      t.temperature' > t.temperature
}
```

```ebnf
axiom_decl ::= "axiom" IDENT "{" expr "}"
```

An incorrect assumption can make verification unsound. Have a domain expert
review axioms before relying on them.

## 6.5 Business goals (Goal, RFC A1)

A `goal` explains why a set of rules exists. Like `safety` and `intent`, it
is a first-class declaration, not a comment.

```intent
goal "Balances stay within the agreed overdraft limit" {
  rationale: "Restrict overdrafts to the approved amount for regulatory compliance"
  stakeholder: ["finance", "compliance"]
  measure: "No audit snapshot has balance < -overdraftLimit"
  realized_by: [BalanceSafety, Transfer, Refund]
}
```

```ebnf
goal_decl  ::= "goal" STRING "{" goal_field+ "}"
goal_field ::= "rationale"   ":" STRING
             | "stakeholder" ":" "[" STRING ("," STRING)* "]"
             | "measure"     ":" STRING
             | "realized_by" ":" "[" IDENT  ("," IDENT)*  "]"
```

Every name in `realized_by` must refer to a declared `safety`, `intent`, or
`theorem`. An unresolved name produces `W0010` in `intent.check_report`. It is
a warning by default and an error under `--strict` in directory mode (Section 8.4).

`intent impact` follows `realized_by` links back to the goals affected by a
change. Goals identify the stakeholders. See the [artifact protocol](../protocol/artifacts.md).

## 6.5.1 Product declaration

`product` says what the whole program is about, which capabilities it has, and
the order to present them in. It is optional; a program has at most one.

```intent
product "Support tickets" {
  summary: "Customers file issues themselves; agents handle them on time"
  capability "Self-service": "From filing a ticket to closing it"
  capability "Hand-over": "Taking, reassigning, and escalating tickets"
}
```

```ebnf
product_decl ::= annotation* "product" STRING "{" product_item* "}"
product_item ::= "summary" ":" STRING
               | "capability" STRING (":" STRING)?
```

- A goal joins a capability with `@capability("name")` or `@guardrail("name")`
  (Section 6.7.1). Capabilities keep their declared order.
- `product`, `summary`, and `capability` have a meaning only here. They are not
  reserved: a field `product: Product` or a label `require product: ...` works.
- The declaration is metadata. It never reaches the solver, does not change any
  verdict, and is not imported with a file.
- Without a `product`, or with one that lists no capability, only duplicate
  declarations are checked. Grouping goals is optional.

| Code | Meaning | Severity |
|---|---|---|
| `E0016` | A second `product` in the program, or a capability declared twice. | Error |
| `W0015` | A goal names an undeclared capability. Notes give the closest name and all declared ones. | Warning; error with `--strict` |
| `S0011` | No goal belongs to a declared capability. | Warning, also with `--strict` |
| `S0012` | A capability has guardrails but no goal it provides. | Info |
| `S0013` | A goal belongs to no capability. | Info |

The last three report something missing, so they apply only when checking a
directory: a single file cannot tell what other files contain.

---

## 6.6 Coverage dimensions (Coverage, RFC A3)

A `coverage` block declares a Cartesian product of dimensions that the rules
should address.

```intent
coverage "permission-matrix" {
  dimensions: {
    role: [Admin, Editor, Viewer, Guest]
    sensitivity: [Public, Internal, Confidential, Secret]
    user_state: [authenticated, banned]
  }
}
```

```ebnf
coverage_decl ::= "coverage" STRING "{" "dimensions" ":" "{" dim+ "}" "}"
dim           ::= IDENT ":" "[" expr ("," expr)* "]"
```

Dimension values are opaque domain labels. The type checker deliberately
does not resolve them. `intent coverage` looks for literal occurrences in the
text of `safety` and `intent` clauses.

Coverage is a review aid, not a completeness proof. It tells reviewers which
combinations nobody has mentioned, not whether the rules handle every input
correctly. See decision 8 in [Design decisions](DECISIONS.md).

## 6.7 Current and proposed behavior (As-is / To-be, RFC A2)

Annotations distinguish what the system does from what it should do.

```intent
@asis
intent LegacyV1(...) { ... }

@tobe
intent NewV2(...) { ... }
```

| Annotation | Meaning | Default `intent check` behavior |
| --- | --- | --- |
| `@asis` | Observed behavior of existing code | Skipped unless `--include-asis` is set |
| `@tobe` | Proposed behavior | Verified |
| None | Current rule | Verified |

During a migration, record the existing behavior with `@asis` and put the
proposed commitments alongside it with `@tobe`. Reviewers can then compare
the two without guessing which rules describe the target.

## 6.7.1 Visualization annotations (`@capability`, `@guardrail`, `@doc`)

These annotations control grouping and explanations in `intent-lang-visualizer`.
They do not contribute constraints to Z3.

```intent
@capability("Self-service support")
goal "Customers can resolve a support request themselves" { realized_by: [CreateTicket, AssignTicket, ...] }

@guardrail("Self-service support")
goal "Customers can act only on their own tickets" { ... }

@doc("Check order ownership and support policy before queuing a ticket.")
intent CreateTicket(c: Customer, t: Ticket, o: Order) { ... }
```

| Annotation | Applies to | Meaning |
| --- | --- | --- |
| `@capability("group")` | `goal` | A capability the system provides. The positional argument identifies a topic group rendered as a subgraph. |
| `@guardrail("group")` | `goal` | A constraint on a capability. Edges within a group do not require shared ownership of its operations. |
| `@doc("sentence")` | `intent` or `goal` in these views | Human-readable text for goal graph and state machine legends and interactive HTML tooltips. |

Without these annotations the visualizer uses a flat graph without a legend.
See the [visualizer guide](../../tools/visualizer/GUIDE.md) for rendering details.

## 6.7.2 Lifecycle annotations (`@lifecycle`, workflow hardening D3)

`@lifecycle` marks an enum as a sequence of business states. Only marked enums
participate in the structural state machine checks (`S0003` through `S0008`).

```intent
@lifecycle
enum RegistrationPhase { Entry, SiteResolved, Registered }

@lifecycle
enum SnQueryPhase { Idle, Querying, Answered }
```

- A program can declare several lifecycles; each is checked on its own.
- An unmarked enum triggers neither a check nor a warning. Domains such as
  transfers and sorting may have no lifecycle. Guessing that an enum such as
  `Priority` is a lifecycle would produce spurious unreachable states.

A state machine is **one field of one type** (`Ticket.status`), not one enum. Two
types sharing an enum have two machines; diagnostics then read
`Status (Ticket.status)`.

Transitions are derived from the clauses and exported as `lifecycles[]` by
`intent symbols`:

| Clause | Derived |
|---|---|
| `require x == A`, `x == A \|\| x == B`, `x != C`, `!(...)` | The set of source states |
| `ensure x' == B`, `x' == B \|\| x' == C`, `x' == if c then B else C` | Destinations |
| `ensure (x == A && c) ==> x' == B` | A move from A only, with condition `c` |
| No `require` mentions `x` | An **entry edge**: the operation creates the entity or applies in every state; the clauses do not tell which |
| `require x == A \|\| other`, `ensure x' == y.status`, or `modifies x` with no `ensure` for it | Undetermined, with the reason; never an unconditional edge |

By default, targets of entry edges are where a life starts and states nothing
leaves are where it ends. If creation happens elsewhere, or there really are
several starts, say so:

```intent
@lifecycle(initial: Packed, terminal: Delivered, terminal: Lost)
enum ParcelState { Packed, Moving, Delivered, Lost }
```

Only `initial` and `terminal` are accepted, naming variants of this enum
(otherwise `W0014`). Without a known start, reachability is not decided. Where a
transition is undetermined, conclusions that depend on it are unknown rather than
defects. Reachable means the clauses allow the path, not that its conditions can
hold together or that a running system stays within the graph.

| Code | Meaning | Default severity |
| --- | --- | --- |
| `S0001` | No goal lists an intent or safety rule in `realized_by`. | Warning |
| `S0002` | An intent has no `example` block. `@asis` intents are exempt. | Warning |
| `S0003` | A lifecycle has no entry edge or no transitions. | Warning |
| `S0004` | Entry edges exist, but some state is unreachable from all of them. | **Error** |
| `S0005` | There is no terminal state: every state has an outgoing edge. | Warning |
| `S0006` | Some state cannot reach any terminal state. | Warning |
| `S0007` | An intent unconditionally asserts mutually exclusive next states, the structural counterpart of `V0020`. | **Error** |
| `S0008` | A declared lifecycle has multiple entry edges. | Warning |
| `S0010` | An intent parameter has a type used by a safety rule but a different name from all its parameters of that type (Section 4). | Warning |
| `S0014` | An operation may modify a field a safety rule depends on (it is in `modifies`), and no `ensure` says to what (Section 4.1). | Warning, also with `--strict` |
| `S0015` | An operation breaks a safety rule that is not attached to it. Comes with an example (Section 4.1). | Warning |
| `S0016` | An operation may break such a rule because its clauses do not rule it out, or that could not be decided. | Warning, also with `--strict`; or info |

`intent check --strict` promotes all warnings in this table to errors. Only
`S0004` and `S0007` are unambiguous defects by default. Creation might happen
outside the file, and a long-lived entity might alternate between `Active` and
`Frozen` without ever reaching a terminal state. Do not invent an operation or
a terminal state just to satisfy a structural check.

**Why `S0008` matters.** Suppose an intent asserts `phase' == X` but uses
`require ctx.devicesFound` instead of `require ctx.phase == DevicesResolved`.
That Boolean condition hides the source state. The checker sees another entry
edge, so `S0004` cannot detect the broken chain: a state with its own entry
edge is reachable by definition. Multiple entry points can also be intentional,
as when an entity can be created by registration or import. This is why `S0008`
is a warning by default.

**Why `S0002` excludes `@asis`.** Examples of existing behavior should come
from production data or existing tests during acceptance. Requiring them all
while modeling invites invented values. In one reverse-engineered service, all
29 intents were `@asis` and 23 lacked examples. Reporting each missing example
would have obscured more useful diagnostics.

## 6.8 Examples (Example, modeling integrity D5)

An `example` anchors a formal requirement in concrete values chosen by the
author. This is specification by example.

```intent
example TransferSafe "Payroll transfer" {
  given:  { sender.balance: 1000, receiver.balance: 50, amount: 300 }
  expect: { sender.balance': 700, receiver.balance': 350 }
}
```

```ebnf
example_decl ::= "example" IDENT STRING? "{" example_section* "}"
example_section ::= ("given" | "expect") ":" "{" binding ("," binding)* "}"
binding      ::= path "'"? ":" literal
```

Examples serve three purposes:

1. **Check the translation from business rules.** `intent check` substitutes
   the values into each clause and the applicable `safety` rules using Z3.
   Invariants use the same post-state and, when applicable, pre-state forms as
   in Section 3. A contradiction produces `V0021` with the offending clause.
   A consistent formula can still disagree with the author's example.
2. **Seed acceptance tests.** With a binding, `intent accept gen` turns examples
   into cases for Python (`pytest`), Go (`go test`), or Rust (`cargo test`).
   Business values complement witnesses chosen by the solver.
3. **Document the behavior.** Stakeholders can review concrete values without
   having to read every formula.

Values in `given` and `expect` must be literals (`E0009`). Paths in `expect`
should be primed (`W0012`). An example may specify only part of the post-state;
the frame still governs fields outside the set of permitted changes.

Negative integer literals are valid, for example `b.velocityY: -164`. The
lexer emits a nonnegative number and the parser folds the prefix minus into the
literal. Negative temperatures, velocities, debts, and deltas therefore work
wherever a positive integer literal would.

## 6.9 Verification results

`intent check` reports one of the following verdicts for each VC:

| Verdict | Meaning |
| --- | --- |
| `verified` | The goal holds under the assumptions. |
| `failed` | The goal does not hold. A counterexample can show pre- and post-state values by path, for example `o.pay = 0 → -1`. |
| `unknown` | Z3 timed out or could not decide the formula. This is **not a pass**. |
| `self-contradictory` | The assumptions are unsatisfiable. Any proof would be vacuous (`V0020`). |
| `error` | The tool cannot give a trustworthy verdict. |
| `skipped` | The encoder cannot express the obligation, currently a theorem with record-typed quantifiers. The summary flags it. By default it does not affect the exit code; `--strict` fails the check. |

One source of `error` is partial rejection of the generated SMT-LIB2:
`Z3 rejected part of the generated SMT-LIB2 (N assertion(s) written, M accepted)`.
Z3 can discard an assertion it cannot parse and continue solving a weaker
problem. A `sat` or `unsat` response would then answer a different question.
The checker compares the number of emitted and accepted assertions and refuses
to give a verdict if they differ.

This is an encoding problem, not a business counterexample. Use `--show-smt`
to inspect the generated input. Section 7 describes one known cause.

## 7. Pure functions

A `function` describes a side-effect-free helper expression.

```intent
function max(a: Int, b: Int) -> Int {
  if a >= b then a else b
}
```

```ebnf
function_decl ::= "function" IDENT "(" param_list ")" "->" type_expr "{" expr "}"
```

> **Function calls are not verified by the current encoder.** Parsing and type
> checking accept the declaration, but the VC generator does not encode the
> body in SMT. A call can therefore refer to an undeclared symbol. Z3 rejects
> the assertion, and `intent check` reports `Z3 rejected part of the generated
> SMT-LIB2` rather than a verdict (Section 6.9).
>
> Inline the function body in the clause to verify it. Ignoring a rejected
> assertion would let the solver answer a weaker problem.

## 8. Modules

### 8.1 Imports

The grammar distinguishes plugin imports from file imports.

> **Implementation limit:** The plugin column below describes the plugin
> design. The 0.5.0 CLI parses plugin paths but does not load plugin packages.
> Use file imports to share types.

```intent
import smarthome
import finance.currency

import "./types/order.intent"
import "./common/helpers.intent"
```

```ebnf
import_decl  ::= "import" import_path
import_path  ::= module_path | STRING_LITERAL
module_path  ::= IDENT ("." IDENT)*
```

| | Plugin import (`import smarthome`) | File import (`import "./foo.intent"`) |
| --- | --- | --- |
| Source | Installed plugin package | A project `.intent` file |
| Types, enums, functions | Provided by the plugin | Imported transitively, dependencies first |
| Intents, goals, examples | Not applicable | Stay in their declaring file |
| Safety rules | Added to verification conditions by the plugin | Not imported; declare them in the file that uses them |
| Axioms | Supplied to the solver by the plugin | Not imported |
| Purpose | Domain infrastructure such as physical constraints or industry rules | Organizing a project |

### 8.2 Qualified names

Qualify a type when multiple imports define the same name:

```intent
import finance
import user

intent Checkout(wallet: finance.Account, profile: user.Account, price: Int) {
  require wallet.balance >= price
  require profile.authenticated
}
```

A file's default qualifier is its filename without the extension. Use `as` to
choose a different alias, especially if two imported files have the same name.

```intent
import "./domains/order.intent"
import "./domains/payment.intent"

import "./domains/payment/types.intent" as billing
import "./domains/user/types.intent" as user

intent ProcessOrder(o: order.Order, wallet: billing.Account, profile: user.Account) {
  require wallet.balance >= o.total
  require profile.authenticated
}
```

```ebnf
import_decl    ::= "import" import_path ("as" IDENT)?
import_path    ::= module_path | STRING_LITERAL
module_path    ::= IDENT ("." IDENT)*
type_expr      ::= qualified_type | IDENT | IDENT "<" type_expr ("," type_expr)* ">"
qualified_type ::= module_name "." IDENT
module_name    ::= IDENT
```

- A plugin path defaults to its final component: `finance.currency` gives `currency`.
- A file path defaults to its filename without `.intent`, unless `as` overrides it.
- You may write `Account` when it is unambiguous.
- An ambiguous type requires a qualifier. A qualified name is valid even if
  the shorter name would be unambiguous.

**Enum variants** can be bare identifiers. If two imported enums share a
variant, the resolver uses the type on the other side of `==` or `!=`
(`p.status == Active`), the path in an `example`, or the expected type of a
function argument. If the context is insufficient, `E0013` asks you to
disambiguate with `alias.Active` or `EnumName.Active`.

Verification output shows renamed symbols as `<module>__<name>` or
`<enum>__<variant>`. Unambiguous names keep their original spelling.

| Code | Meaning |
| --- | --- |
| `E0010` | The imported file is missing, unreadable, or cannot be parsed. |
| `E0011` | The import graph contains a cycle. |
| `E0012` | The module alias is unknown or does not export the named type or variant. |
| `E0013` | A type or variant is ambiguous, or one alias refers to two files. |
| `E0014` | A type, enum, or function name is duplicated within a file, or an intent, safety rule, or theorem name is duplicated in the program. |

### 8.3 Annotations

```intent
@source("PRD-2024-Q1", section: "3.2.1")
@priority(P0)
intent PaymentSafe(...) { ... }
```

```ebnf
annotation      ::= "@" IDENT ("(" annotation_args? ")")?
annotation_args ::= annotation_arg ("," annotation_arg)*
annotation_arg  ::= (IDENT ":")? expr
```

Annotations may precede any declaration except `import`. The syntax tree keeps
them all. Except for `@concept` and `@id`, the checker does not interpret their arguments.

| Annotation | Location | Meaning |
| --- | --- | --- |
| `@tobe` / `@asis` | Intent | Target behavior (checked) or existing behavior (skipped by default). Combining them is `E0015`. |
| `@source(...)` | Any declaration that accepts annotations | Origin of the requirement |
| `@doc("...")` | Any declaration that accepts annotations | One-sentence description |
| `@capability("topic")` / `@guardrail("topic")` | Goal | Kind of goal and topic group |
| `@id("<id>")` | Goal | Stable identity of the goal. A goal's name is prose; when it is reworded, `intent diff` and downstream tools recognize the goal by its id. Takes exactly one string, unique across the program (`E0014`). |
| `@lifecycle` | Enum | Enables lifecycle checks |
| `@concept("<id>")` | Type or enum | Corresponding concept in an external vocabulary. Takes exactly one string, passed unchanged to the symbol inventory. |

- An unknown annotation produces warning `W0013`. Register project annotations
  such as `priority` with `--allow-annotation priority`. The option is repeatable.
- A misplaced built-in annotation or invalid `@concept` or `@id` argument produces
  warning `W0014`.
- Fields cannot carry annotations.

### 8.4 Programs and directory checks

`intent check <directory>` treats all `.intent` files under the directory,
including subdirectories, as one program. It does not assume a file count or
naming convention.

**Each file remains a scope.** Type checking, verification conditions, and
examples are local to a file. Types are shared only through `import`, never
just because files share a directory. A `safety` rule applies only to intents
in its own file.

**Program-level checks** cover relationships that individual files cannot see:

| Code | Check | Severity |
| --- | --- | --- |
| `E0014` | Intent, safety, and theorem names must be unique across the program. They are cross-file goal references and prefixes of clause IDs. | Error |
| `W0010` | `realized_by` names a declaration that does not exist in the program. | Warning; error under `--strict` |
| `S0009` | A goal omits `realized_by` or provides an empty list. | Warning; error under `--strict` |
| `S0001` | No goal in the program claims an intent or safety rule. | Warning; error under `--strict` |
| `S0003` through `S0008` | Analyze each `@lifecycle` enum using transitions from all files that use it. | Same as in single-file mode |

When checking a single file, the checker does not analyze the state machine of
an imported lifecycle enum. Its transitions may live in other files, so the
partial view could report defects that do not exist.

## 9. Expressions

```ebnf
expr ::= literal | IDENT | IDENT "'"
       | "after" "(" expr ")"
       | expr "." IDENT | expr "." IDENT "'"
       | "!" expr | "-" expr
       | expr binop expr
       | "if" expr "then" expr "else" expr
       | "forall" typed_vars "," expr
       | "exists" typed_vars "," expr
       | IDENT "(" expr_list ")"
       | expr "[" expr "]"
       | "(" expr ")"

binop ::= "==" | "!=" | "<" | "<=" | ">" | ">="
        | "+" | "-" | "*" | "/" | "%"
        | "&&" | "||" | "==>"
```

### Precedence, lowest to highest

| Level | Operators | Associativity |
| --- | --- | --- |
| 1 | `==>` | Right |
| 2 | `\|\|` | Left |
| 3 | `&&` | Left |
| 4 | `==`, `!=` | None |
| 5 | `<`, `<=`, `>`, `>=` | None |
| 6 | `+`, `-` | Left |
| 7 | `*`, `/`, `%` | Left |
| 8 | `!`, unary `-` | Prefix |
| 9 | `.`, `'`, `[]` | Postfix |

## 10. SMT encoding

### Type mapping

| intent-lang | SMT-LIB2 |
| --- | --- |
| `Int` | `Int` |
| `Bool` | `Bool` |
| `String` | `String` |
| Record parameter | Separate pre- and post-state constants per field, such as `\|o.pay\|` and `\|o.pay'\|` |
| Enum | `(declare-datatype ...)` |
| `Seq<T>` | `(Array Int T)` |
| `Set<T>` | `(Array T Bool)` |

### Intent verification by refutation

The following schematic encoding looks for a state that satisfies the
assumptions but violates at least one post-state goal:

```smt2
(assert R1)              ; require
(assert R2)
(assert E1)              ; ensure defines the post-state and is assumed
(assert E2)
(assert V1)              ; pre-state invariant
(assert F1)              ; frame: x' == x outside the permitted changes (D2)
(assert (not (and V1_prime S1_prime)))  ; negate the invariant and safety goals
(check-sat)
```

`sat` yields a counterexample. `unsat` means no violation is possible under
the assumptions, subject to the vacuity check.

**Vacuity check (`V0020`, D1).** If the first query returns `unsat`, the
verifier checks the assumptions again without the negated goals:
`(assert R*) (assert E*) (assert V*) (assert F*) (check-sat)`.
Another `unsat` means the clauses contradict each other. The verdict is
`self-contradictory`. A `sat` model also supplies a witness for the successful
path (D8).

### Theorem verification

```smt2
(assert (not <theorem_body>))
(check-sat)
```

## 11. Diagnostics

These examples illustrate the diagnostic information in a `rustc`-style
layout. The exact CLI rendering may differ.

```text
error[E0001]: type mismatch
  --> transfer.intent:12:11
   |
12 |   require amount > "zero"
   |                     ^^^^^^ expected Int, found String

error[V0001]: verification failed
  --> transfer.intent:49:3
   |
49 |   ensure sender.balance' == sender.balance - amount - 1
   |   ^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^^ cannot be verified
   |
   = counterexample:
       sender.balance = 100, receiver.balance = 50, amount = 10
     expected: 149 == 150 (off-by-one)
```

### Inspecting implicit safety rules

Matching safety rules in scope are implicitly added to the verification
condition (Section 4). To make the check auditable, diagnostics should identify
the applied rules and any rules excluded because their parameters did not
match. For example:

```text
info[V0010]: verification context
  --> smarthome.intent:25:1
   |
25 | intent SetTemperature(...) { ... }
   |
   = applied safety rules:
     - HomeSafety.invariant[1]: !home.occupied ==> home.frontDoor.locked
     - HomeSafety.invariant[2]: home.frontDoor.open ==> !home.frontDoor.locked
   = effective verification condition:
     (require_1 AND require_2 AND ensure_1 AND safety_1 AND safety_2 AND frame)
       implies (safety_1' AND safety_2')
```

Use `intent check --show-safety` to see which rules apply and `--show-smt` to
inspect the actual solver input. These views let both human reviewers and
coding agents investigate the assumptions behind a verdict.
