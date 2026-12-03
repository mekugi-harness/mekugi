# Edit evidence

## Execution and review

A shell command or stock `apply_patch` can change the filesystem without
taking evidence snapshots or creating a durable change ID. This applies to
agent commands and interactive user shell. A live patch preview or a
completed patch in Activity is not a Saved Diff entry.

`mchanges`, Saved Diff, rewind and agent handoffs can still consume
[retained records](../../mekugi-tui/modules/changehistory/SPEC.md) from
historical patches, `mchanges revert` and `apply`. Old shell-write, user-shell and VCS
diagnostic records are skipped. Their IDs are not reused.
An empty Saved Diff means no saved evidence, not an unchanged workspace.
Rewind is not a workspace checkpoint.
