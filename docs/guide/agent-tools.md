# Agent tools and change review

Inside `exec`, pass the command or image path first and any options
second. For example, `await tools.exec_command("pwd", {workdir: "src"})`
runs in `src` without moving the thread. Use `tools.title("Fix login")`
to set the title and `tools.get_context_remaining()` to check the budget.
Look up the current session's tool signatures in `ALL_TOOLS`.
Single-object calls still work. Don't repeat the first argument in the
options object or pass extra arguments.

Call `cd(path)` once per JavaScript cell to move this thread. It takes
effect only after the cell succeeds. Later statements in the same cell
still use the original directory. For example:

```js
const run = await tools.exec_command("git worktree add ../fix");
if (run.exit_code === 0) cd("../fix");
else text(run);
```

The next step uses the new directory for relative files, shell commands,
instructions and skills. The same thread moves in the sidebar and resumes
there. Paths can be relative or absolute. Return with another `cd` even
after edits. To remove the current worktree, run `cd(mainPath)` in one
cell and remove the worktree in the next. That way, commands and hooks
already run from the surviving checkout.

If a command removes the current directory before the switch commits,
local tool hooks use the command's surviving `workdir` or the nearest
existing parent. Project hooks never run from a fallback directory.
A relative `cd('../..')` can still return from a removed worktree.

Finish pending cells and commands first. The thread needs one local
environment it controls. A failed or cancelled cell doesn't move it.
A shell `cd` or a command's `workdir` affects that command only.

## Filesystem edits

Agents edit files in JavaScript with the built-in `fs` promises subset.
Paths are relative to the step's working directory unless absolute. For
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
Ordinary filesystem calls use the executor's host permissions (OS-level
sandboxing has been removed). A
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

For reads, `mcat`, `mfinspect`, `msymbol` and `mchanges` skip unknown flags.
Only the flag itself is skipped, so `mcat -r file.rs 1:5` reads lines 1 to 5.
Use `--` before paths starting with a dash. Commands that can write files
(`mchanges apply`, `mchanges revert` and `mrun`) still reject unknown flags.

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

Both filesystem edits and agent shell commands can produce change IDs
without a Git checkout. Each command compares only the directory it starts
in and its descendants. For example, with `workdir: "src"`, writing
`main.rs` counts but writing `../README.md` does not. A shell `cd` doesn't
move the comparison. A successful cell's `cd(path)` changes the default
for later commands.

Shell capture uses the Git executable but creates no `.git` in your
directory. It skips broad roots such as your home and the system temp
directory, Git metadata and Mekugi's own session storage. Undo and reapply
use the original paths and stop if the recorded starting directory or
checkout is gone or has been replaced. You can still view the diff and
undo unaffected paths separately. Use the current version for undo and
reapply: older versions don't check the starting directory.

In a Git checkout, `mchanges` paths stay relative to the checkout root.
Elsewhere they're relative to the command's starting directory. If a
path filter matches the same name in multiple projects, narrow the range
of change IDs before applying or reverting.

For example, if the agent runs a formatter, Mekugi compares eligible files
at launch and confirmed exit, including dirty and untracked files. Its
private Git index leaves your staging area alone. An edit you make while
the formatter runs can appear in the same record. A nonzero exit can
still have a diff. A running command has no final diff, and a command
that changes nothing gets no ID. Interactive user shell (`!`) does not
produce its own records.

When you add or remove a Git worktree, Mekugi omits the checkout's
unchanged files from new edit records. This also applies when worktree
cleanup overlaps `git branch -d`. When you rebase or cherry-pick, files
brought in from another branch do not appear as agent edits. The Git
command stays in the transcript. Edits in the same command still count.
If Mekugi cannot verify a Git change, it keeps the file in the diff.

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
