# ADR-0006: Persistent follow-through and communication

- Status: Accepted
- Date: 2026-12-31
- Related: [ADR-0007](0007-native-waits.md)

## Decision

Persistent changes when the agent considers the task done. Before
finishing, the agent asks what it would do if the user said “keep going”.
It performs useful, authorized improvements and verifies the result. An
unfinished operation is not a reason to stop. User limits still win.

Keep the model catalog responsible for eligibility, provider effort
mapping and the budget. Explain the rolling deadline in the budget
instructions themselves. Bundled Astra gets 24 hours, refreshed every
12 hours. This is guidance, not a minimum runtime or a cancellation
timer. Use the shell's `date` command for an explicit time check.

Use completion notifications and interruptible waits for finite work.
A one-time check is not a recurring automation. Describe the next action
in the first person in the wait's `reason`. Do not add a clock tool,
a separate status tool or a second history summary.

## Communication

Bundled GPT models use commentary for mid-turn updates. Keep
`send_message_to_user_async` for clients and models that need explicit
delivery, including messages sent inside a running JavaScript cell.
The tool emits an async message and returns without ending the turn.
Questions that need a reply use `request_user_input_async` independently.

## Consequences

The common behavior does not depend on a particular client's rendering
of commentary or on a private client tool. This decision does not enable
Persistent for additional providers. Defer advisory cost budgets until
there is a consumer. They would replace, not supplement, a model's
deadline and would not enforce a spending cap.
