# Support ticket lifecycle

**English** · [简体中文](README.md) · [Examples](../../README.md)

Can a customer reopen a resolved ticket? Follow `CustomerRejectResolved` from
`Resolved` back to `InProgress`. Confirmation or automatic closure instead moves
the ticket to `Closed`.

The visualizer infers each transition from a `require` on the current state
and an `ensure` on the next state in the [ticket model](../../requirements/ticket.intent).
Open the bundled [index.html](index.html) locally to explore the goals, safety
rules, scenarios, and source. The business descriptions and the
[product brief](../../../docs/requirements/ticket-system-prd.md) are in Chinese.

```mermaid
stateDiagram-v2
    [*] --> Pending: CreateTicket/CreateTicketSoftReview
    AwaitingCustomer --> InProgress: CustomerReplyDuringWait
    AwaitingCustomer --> Pending: TransferTicket
    AwaitingCustomer --> Resolved: ResolveTicket
    InProgress --> AwaitingCustomer: SetAwaitingCustomer
    InProgress --> Cancelled: CancelTicket
    InProgress --> Pending: TransferTicket
    InProgress --> Resolved: ResolveTicket
    Pending --> Cancelled: CancelTicket
    Pending --> InProgress: AgentPublicReply/AssignTicket
    Resolved --> Closed: AutoCloseResolved/CustomerConfirmResolved
    Resolved --> InProgress: CustomerRejectResolved
    Cancelled --> [*]
    Closed --> [*]
```

## Regenerate the diagrams

From the repository root, run:

```bash
cargo run -p intent-lang-visualizer -- examples/requirements/ticket.intent --all --output-dir examples/viz-demo/ticket
```

`--all` writes the Mermaid files and an interactive `index.html`. For just the
interactive page, replace `--all --output-dir examples/viz-demo/ticket` with
`--interactive -o ticket.html`.

The interactive page lists the safety rules in a table. To see a separate
Mermaid graph connecting each rule to the types it constrains, run:

```bash
cargo run -p intent-lang-visualizer -- examples/requirements/ticket.intent --type safety-network
```
