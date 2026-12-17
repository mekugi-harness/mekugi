# Agent tools and change review

## Filesystem edits

Agents edit files in JavaScript with the built-in `fs` promises subset.
Paths are relative to the turn's working directory unless absolute. For
example, the agent can make a checked literal edit.

```js
await utils.replaceFile("settings.ini", "mode=off", "mode=manual");
```

The literal form accepts the same match count and line bounds as
`utils.replaceText`. To make several edits in one file, pass a function that
takes and returns text. It can be async. An unchanged result skips the write.
A file that is not valid UTF-8 is rejected without changes.

`readFile` returns the whole file as UTF-8 text. `writeFile` replaces
the contents by default. Pass `{ flag: "wx" }` to create a file only if
it doesn't exist. Use `copyFile` to copy bytes, including binary files,
`rename` to move an entry, and `chmod` to set its mode. `mkdir` can
create missing parents with `{ recursive: true }`. `rm` removes a file
or link, and needs `{ recursive: true }` to remove a directory.

For a structured file such as a task record, return the updated value:

```js
await utils.updateJson("task.json", task => ({ ...task, note: "Verified" }));
```

These helpers use the same filesystem reads and writes. They do not lock
the file across the edit.

If a cell writes two files and then throws or is interrupted, Mekugi
rolls back those writes. Changes are visible while the cell runs.
A yield keeps edits pending until the cell finishes. Caught errors and
literal match diagnostics let other edits stand. Running a shell command
or sending it input commits pending edits and disables automatic rollback
for that cell. If an edit conflicts with your changes or lacks a complete
capture, Mekugi reports an incomplete rollback. Check Saved Diff and the
working files before retrying.

`fs` needs no import. Mekugi does not ship an `apply_patch` tool or CLI.
Ordinary filesystem calls use the executor's host permissions. A
read-only or workspace-write profile does not restrict these calls. A
write through a symlink changes its target. Recursive removal does not
follow links in the tree and can fail after removing some entries. See the
[removal rules](../contracts/change-evidence.md#recursive-removal-authorization)
for protected directories and approval outside local roots.

## Wrapped-session helpers

Wrapped sessions put these on the agent's `PATH` and describe them in its
instructions. Ask for one by name when you want a specific read or review:

| Command | Purpose | Requirements |
| --- | --- | --- |
| `mrun` | Bound foreground output, keeping the ending by default; `--head` keeps the beginning; data outside the window is discarded | The wrapped command |
| `mchanges` | Review/compose/revert/reapply captured edits by ID | Captured-change store |
| `mcat` | Batched UTF-8 reads, ranges, tails, and frozen output files | None |
| `msymbol` | Batched definitions/references | Go: `gopls`; JS/TS/JSON: TypeScript 7 `tsc`; Python: `pyright-langserver`; Rust: see below |
| `mfinspect` | Structural outlines | None |

Shell commands receive `SESSION_TMP`, a prepared private scratch directory
appended to `PATH` and listed in the model's environment facts
(`on_path="true"` on `<session_tmp>`). Use `"$SESSION_TMP/name"` instead of
creating a directory or repeating its absolute path; executable scripts placed
there can also be invoked by name. Descendants share the root session's
directory, and resume reuses it. Files remain until the OS or user cleans
temporary storage; keep durable deliverables elsewhere. Use distinct names when
agents work concurrently.

```sh
mcat --number source.ts 10-20 40:60
mfinspect source.ts
```

### Rust semantic queries

Rust queries require a working `rust-analyzer`, the Cargo project's selected installed
Cargo/Rust toolchain, matching `rust-src`, cached dependencies and a current `Cargo.lock`.
A rustup analyzer shim alone does not establish that the analyzer is installed.
Prepare dependencies separately, from the Cargo project directory:

```sh
rustup component add rust-src
cargo fetch --locked
```

If the analyzer reports missing standard-library metadata dependencies, prepare that
selected toolchain's source dependency cache too. Its manifest may require Cargo's
unstable manifest features even on a stable toolchain; fetching does not build it:

```sh
RUSTC_BOOTSTRAP=1 cargo fetch --locked --manifest-path "$(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml"
```

Queries themselves are offline and install nothing. Build scripts, procedural macros
and checks stay disabled. Results apply to the selected target and default features;
incomplete coverage is nonzero even when useful source rows are returned. Large cold
queries can exceed the shared 30-second deadline.

## Captured changes

Filesystem edits can produce change IDs even outside Git. To capture agent
**shell** changes too, start the session at the root of a Git worktree.
Starting in a subdirectory does not qualify. Later commands can change
directories without changing the root being compared.

For example, if the agent runs a formatter, Mekugi compares eligible files
at launch and confirmed exit, including dirty and untracked files. Its
private Git index leaves your staging area alone. An edit you make while
the formatter runs can appear in the same record. A nonzero exit can
still have a diff. A running command has no final diff, and a command
that changes nothing gets no ID. Interactive user shell (`!`) does not
produce its own records.

Shell capture excludes paths matched by workspace `.ignore` or `.gitignore`
rules, even if tracked; `fs` captures every admitted edit regardless of
ignore files. Exclusion affects shell evidence, not what can change.
An empty Saved Diff is not proof that the workspace is unchanged. Older
patch and shell-observer records no longer appear in change history.

Ask the agent to run `mchanges --list` to find IDs or `mchanges` to see
its own composed diff. If `amber2` is the formatter run, for example,
the agent can inspect it alongside other edits without changing any files.

```sh
mchanges amber1..amber3 --summary
mchanges amber2 settings.ini
mchanges amber1..amber3 --history
```

The summary lists net changes across the range. The second command shows
only the recorded patch for that file. History shows each operation even
when later edits cancel it out. Pass IDs to another agent in the session
to review the same evidence without relying on the current working files.

To undo just the formatter's change to that file, ask the agent to run
`mchanges revert amber2 settings.ini`. To reapply the original change,
use `mchanges apply amber2 settings.ini`. Both write to the workspace
and record successful reversals. They require restorable evidence and
stop on conflicts rather than overwriting later edits. See the
[edit evidence contract](../contracts/change-evidence.md) for capture limits.

## Task files

On multi-step project work, Mekugi gives Main built-in task-file instructions.
A personal task-file guide or hook is not needed. Single-step work can end
without creating a task file.

When Main uses a task file, it checks that file before ending its turn.
Files live in `$XDG_STATE_HOME/agent-work` (by default
`~/.local/state/agent-work`). Only `codex-<session-id>.json` and numbered
siblings such as `codex-<session-id>-2.json` count. A session with no task
files works as before.

Main continues the same turn to address invalid files first, then pending
or active steps unless their task is blocked or done. This check works
even with user hooks disabled. It never prevents an interrupt or runs
for a delegate, Side, or One-off thread.

Task updates appear inline. Open Details to inspect the recorded change.
If a file cannot be read as a task, the warning explains why. A checklist
marked **Previous** describes an earlier valid version. Task updates
stay out of Saved Diff and workspace counts, even when the same command
edited project files. Ordinary `mchanges revert` and `mchanges apply` ranges
skip task edits. To restore them, use [rewind](sessions.md#rewind).

## Inline visualizations

Ask Main to visualize a process or show a comparison. Mekugi teaches the
agent to publish read-only content directly in the transcript, without
writing to the workspace. Tables and structured text render in both clients.
WebUI can show a bar comparison, a flow diagram with labeled connections, or
a line chart whose points and exact data readers can inspect.

In the terminal, bars show a data summary. A flow diagram or line chart stays
visible in the transcript as a titled notice with a text summary and a prompt
to open that thread in WebUI. Reopen the session to see the same published
result.
