# intent-lang

**English** · [简体中文](README_zh.md) · [Download](docs/DOWNLOAD.md) · [Examples](examples/README.md) · [Language reference](docs/lang/SPEC_en.md)

[![CI](https://github.com/popsicle-lab/intent-lang/actions/workflows/ci.yml/badge.svg)](https://github.com/popsicle-lab/intent-lang/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/popsicle-lab/intent-lang)](https://github.com/popsicle-lab/intent-lang/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](Cargo.toml)

**Test your requirements before there's code to test.**

intent-lang is a requirements modeling language with **formal verification** built in.
Write your business rules in a `.intent` file or ask an AI coding agent to draft them.
`intent check` uses the [Z3 SMT solver](https://github.com/Z3Prover/z3) to find a
counterexample or prove that a rule holds for every case your model allows.

Verification runs locally. No application code, AI service, or handwritten proof required.

**Already have code?** With a binding file, [`intent accept`](examples/acceptance/README_en.md)
generates and runs acceptance tests from the same rules for **Python** (`pytest`),
**Go** (`go test`), and **Rust** (`cargo test`).

## The ¥14 order nobody tried

A food delivery app accepts coupons like “¥10 off orders of ¥30 or more.”
The discount can't exceed the minimum spend, so a coupon alone can never
make the bill negative. Then Product proposes a promotion.

> **Finance's standing rule:** A meal can be free, but we can't pay someone to eat it.
>
> **Product's proposal:** Take ¥15 off every customer's first order, with or without a coupon.

| First order | Coupon | Amount due | Result |
| --- | --- | --- | --- |
| ¥50 | ¥10 off ¥30 | 50 − 10 − 15 = **¥25** | Product's example passes |
| ¥14 | None | 14 − 0 − 15 = **−¥1** | Finance's rule fails |

**You supply the first row. Z3 finds the second.** Product and Finance can see
exactly where their rules conflict before anyone writes the checkout code.

## Try it

[Download the CLI](docs/DOWNLOAD.md) for Linux, macOS, or Windows and put `intent`
on your `PATH`. Z3 is included.

Save this as `delivery.intent`. Amounts are in whole yuan. A coupon with zero
threshold and zero discount represents an order without a coupon.

```intent
type Order  { amount: Int  due: Int }
type Coupon { threshold: Int  discount: Int }
type User   { isNew: Bool }

@guardrail("Checkout")
@doc("Finance allows free meals, not cash payouts.")
goal "The amount due is never negative" {
  realized_by: [Pricing, FirstOrder]
}

safety Pricing(order: Order, coupon: Coupon) {
  invariant order.amount > 0
  invariant 0 <= coupon.discount && coupon.discount <= coupon.threshold
  invariant order.due >= 0
}

@tobe
@doc("New customers can combine the welcome offer with one coupon.")
intent FirstOrder(order: Order, coupon: Coupon, user: User) {
  modifies order.due, user.isNew
  require first: user.isNew else reject
  require eligible: order.amount >= coupon.threshold else reject
  ensure price: order.due' == order.amount - coupon.discount - 15
  ensure used: user.isNew' == false
}

example FirstOrder "50 yuan with a coupon" {
  given:  { order.amount: 50, order.due: 0, user.isNew: true,
            coupon.threshold: 30, coupon.discount: 10 }
  expect: { order.due': 25, user.isNew': false }
}
```

`require` sets eligibility. `ensure` describes the result: the apostrophe in
`order.due'` means **after checkout**. The `safety` rules must still hold then.

```bash
intent check --strict delivery.intent
```

This check **should fail** (exit code 1). Here's an excerpt from one run.
Z3 may find a different counterexample.

```text
❌ intent FirstOrder — FAILED
     coupon.discount = 0, coupon.threshold = 0, order.amount = 14,
     order.due = 0 → -1, user.isNew = true → false
✅ example FirstOrder "50 yuan with a coupon" — verified
```

### What formal verification adds

The `example` checks **one order**: does the ¥50 meal cost ¥25? To verify the
invariant, Z3 asks a different question: **can any eligible order satisfy the
pricing formula and still end up with `order.due' < 0`?**

One such order shows that the promotion can break Finance's rule.
If Z3 proves that no such order exists,
the guarantee holds for every eligible order under the stated assumptions.
An `unknown` result is not a proof.

Run `intent check --show-smt delivery.intent` to inspect the SMT-LIB formulas sent to Z3.

## From a product brief to CI

Start with one rule that's expensive to get wrong: a refund limit, an access
policy, or a billing calculation. Keep the `.intent` file next to the code.

| Question | What to use |
| --- | --- |
| Do the rules survive late, reordered or repeated messages? | `intent explore` runs the operations in every order and shows the shortest sequence that breaks a safety rule; `intent replay` runs it against the implementation. |
| What changed in this pull request? | `intent diff` compares two files or directories and has the solver decide which operations accept or promise more or less, with an example each. `intent impact` lists affected goals and coverage scenarios. |
| What should we test? | `intent testspec` lists success scenarios and cases that violate each precondition. |
| What did we miss? | `intent coverage` lists uncovered combinations of [declared dimensions](examples/requirements/billing.intent). `intent check --strict` flags missing examples and unreachable `@lifecycle` states. |
| Can the team review it visually? | The [visualizer](tools/visualizer/README.md) renders goals and state transitions as Mermaid or interactive HTML. See the [support ticket walkthrough](examples/viz-demo/ticket/README_en.md). |
| Can CI check a whole directory? | Try `intent --format json check --strict examples/acceptance` from the repository root for a [structured report](docs/protocol/artifacts.md). |

**Does the code follow the rules?** `verified` applies to the model, not the
implementation. `intent accept check` validates the mapping from operations to
code. `intent accept gen` writes the tests for inspection. `intent accept run`
generates and runs them, then reports failures by clause ID. In the
[transfer demo](examples/acceptance/README_en.md), all three implementations
can run in one command. A one-unit overcharge points to `TransferSafe/debit`.

### Working with an AI coding agent

An AI-generated rule and its example can share the same blind spot. Ask the
agent to check the proposal against the business constraints:

> Run `intent check --strict delivery.intent` without changing the requirements.
> Explain which rule the counterexample violates and why the example still passes.

Use [write-intent](.agents/skills/write-intent/SKILL.md) to draft proposed behavior
(`@tobe`) from a product brief. For existing systems, start with
[extract-facts](.agents/skills/extract-facts/SKILL.md), review the facts, then model
current behavior (`@asis`). `intent trace` flags confirmed facts missing from the
model. Use `intent check --include-asis` to check both kinds of intent.

Z3 can only check the rules you wrote. Review the examples with the people who
own the rules. Once they agree, use
[implement-testspec](.agents/skills/implement-testspec/SKILL.md) in a fresh session
so the agent writing acceptance tests doesn't silently change the requirements to fit the code.

## Build and contribute

Building from source requires [Rust](https://rustup.rs/), [CMake](https://cmake.org/),
and a C++ toolchain to compile the bundled Z3. To exercise all three acceptance
adapters, also install Go and Python 3 with `pytest`.

```bash
git clone https://github.com/popsicle-lab/intent-lang.git
cd intent-lang
cargo build --release --locked -p intent-lang-cli
./target/release/intent check --strict examples/acceptance/transfer.intent
cargo test --workspace
```

Have a rule that's hard to express or a counterexample you didn't expect?
[Open an issue](https://github.com/popsicle-lab/intent-lang/issues/new) with a small
`.intent` file and the outcome you expected. Examples, documentation improvements,
and pull requests are welcome.

[Project scope](docs/lang/POSITIONING.md) · [Language design](docs/lang/DECISIONS.md) · [Editor support](tools/grammar/README.md) · [Changelog](CHANGELOG.md) · [MIT license](Cargo.toml)
