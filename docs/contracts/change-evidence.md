# Edit evidence

## Execution and review

Agent filesystem calls and qualifying agent shell runs publish verified
changes for `mchanges`, Saved Diff, rewind and agent handoffs. Interactive
user shell does not publish changes. Mekugi does not provide an
`apply_patch` tool or CLI.

The [change store](../../mekugi-tui/modules/changehistory/SPEC.md) also
retains reversals from `mchanges revert` and `apply`. Old patch,
shell-write, user-shell and VCS diagnostic records are skipped without
reusing their IDs.
An empty Saved Diff means no saved evidence, not an unchanged workspace.
Rewind is not a workspace checkpoint.

Saved review groups capture IDs by originating user turn before composing
files. A shell belongs to its launch turn even if it exits later.
Delegate turns follow recorded causal roots. Missing links remain
unattributed. Later corrections do not rewrite earlier turn patches.
Individual IDs describe the original edits, not the hunks of a net diff.
When selected edits lack a continuous baseline, the grouped browser
review offers the original patches instead of a misleading net diff.
Turn summaries on metadata-only catalogs carry IDs, not paths or counts.
Read paths from the paginated file catalog.

## Agent-authored changes

Stock JS cells expose a [seven-method `fs` global][fs] on the turn
executor. In the full tool catalog, the supported call forms follow the
global helpers. Agents use `fs` rather than shell or Python for edits
they author. [Live Diff](#live-diff-during-generation) previews the changes
in memory while the cell is being written. Only the finished cell can
change real files and publish their observed effects.

The global needs no import. Read text with
`fs.readFile(path, "utf8")`, transform it in the cell, and pass the result
to `fs.writeFile`. Use the other methods directly for filesystem entries.
There is no `fs.edit` method; `fs` stays aligned with Node's
`fs/promises` subset.

For literal edits, cells also expose the pure helper
`utils.replaceText(content, oldText, newText, { expected?: number, start?: number, end?: number }?)`. It
performs literal non-overlapping replacement (no regex or `$` replacement
patterns), optionally scoped to 1-based inclusive `start`/`end` line bounds
(`end` beyond EOF clamps to the file's last line, like `mcat`).
In live cells, only a non-string `content` throws `TypeError`;
unless `oldText` matches `expected` times (default `1`) or if `oldText`,
`newText`, or `options` is invalid, it records a cell error (with a bounded
`oldText` preview and 1-based match line numbers when `count > 0`) and returns
`content` unchanged so remaining edits still run and all failed edits report
together at cell completion. It runs in both live cells and Live Diff replay,
streaming provisional writes as `newText` grows inside `fs.writeFile`; replay
stops cleanly on unfinished invalid arguments and passes through unchanged on
completed non-matching calls.

On zero matches, live cells can also report the first line where the
literal fits after ignoring indentation, CRLF versus LF, or both.
Otherwise a multiline literal can yield the line number and a short
preview of its longest distinctive surviving line. Hints use absolute
line numbers within the selected range. They never authorize a write.

`utils.replaceFile(path, transform)` reads a UTF-8 file and awaits a string
result. Return the input string to skip the write and record an unchanged
receipt. A file that is not valid UTF-8 fails with
`ERR_ENCODING_INVALID_ENCODED_DATA` before the transform runs, in live cells
and Live Diff replay, so an edit never rewrites its malformed bytes.
`fs.readFile` still decodes them to U+FFFD, as Node does. To make a single literal edit, use the shorthand, which takes the
same match count and line bounds as `utils.replaceText`.

```js
await utils.replaceFile("settings.ini", "mode=off", "mode=manual");
```

[fs]: ../../codex-rs/code-mode-protocol/src/agent-fs.d.ts

**Recovering a failed cell.** A failed JavaScript body of at least 1,500
characters can receive a `Recover:` hint. Compilation failures qualify,
as do runtime failures before any side effect. A filesystem read or a
literal mismatch without a write is safe. A dispatched write, shell call,
`store`, message or tool with unknown effects rules out recovery, even
if the operation failed or was rolled back.

Use the ID in the hint and send only the edit in a new `exec` call:

```text
// @exec: {"recover":"r1"}
@@ 2
-const answer = ;
+const answer = 42;
```

Line numbers count the original JavaScript body from 1, excluding its
pragma. Each `@@ <line>` hunk starts there. A bare `@@` needs a unique
match. Prefix unchanged context with a space. Use literal lines without
escaping them for JavaScript or JSON. Keep hunks ordered and disjoint.
Omit file names. The diff is not a preview program or a filesystem edit.
Only the repaired script can run and publish changes.

Mismatches leave the target usable. A valid edit consumes it before
dispatch. Another eligible failure receives a new ID for the amended
body. Timing and output limits and any per-call MCP workdir carry over
unless overridden.

A session keeps up to four sources totaling at most 256 KiB. Separately,
it remembers the last four consumed targets so an identical retry returns
the attempt handle without running the script again. Older IDs expire.
A reset or workspace change invalidates prior targets.

### Calls and evidence

The declaration limits which calls are exposed. For admitted calls, match
[Node's filesystem promises](https://nodejs.org/api/fs.html#promises-api)
on the executor platform, including filesystem error codes. Resolve
relative paths from the executor's turn cwd. Ordinary operations use the
executor process's filesystem permissions, including on targets reached
through links. A selected read-only or workspace-write profile does not
sandbox these calls. Recursive directory removal still follows the
[authorization rules](#recursive-removal-authorization). Evidence rules do
not redefine what a successful call changes.

- `readFile(path, "utf8")` decodes with Node's UTF-8 semantics, including
  replacement characters for malformed bytes. Embedded NUL is data.
  `writeFile` encodes the supplied string as UTF-8. A read returns the whole
  file to JavaScript. Printing it uses the existing cell output budget
  and spill behavior. With the default `"w"`, write through
  an existing file, truncating it even for empty data. With `"wx"`,
  create exclusively. Even a dangling final symlink gives `EEXIST`.
  A read returns no version. A later write can overwrite intervening edits.
- For `notes.md → shared.md`, read, ordinary write, copy (either end)
  and chmod follow the link. Writing to `notes.md` changes `shared.md`,
  not the link entry. Ordinary writes and copies to a dangling link can
  create its target. `rename` and `rm` act on the named link entry.
- `copyFile` copies bytes without passing them through the cell. Match
  Node's platform behavior for destination permissions. On Linux, copying
  a `0751` file over a `0600` file makes the destination `0751`.
  `rename` replaces a compatible destination and rejects a cross-device
  move with `EXDEV`. Two names for the same inode do not lose data.
- `mkdir` creates one directory and resolves to `undefined`. Recursive
  creation returns the first directory created, or `undefined` when
  none was needed. If `a` does not exist, calling
  `fs.mkdir("a/b", { recursive: true })` returns `"a"`. At a directory link,
  recursive creation succeeds without creating anything and nonrecursive
  creation gives `EEXIST`. For `chmod`, `"0644"` and `0o644` mean the
  same thing. The number `644` is decimal.
- `rm` unlinks a file or symlink. Removing a directory requires
  `{ recursive: true }` and the [tree rules](#recursive-removal-authorization).
  Do not traverse symlinks inside it. If `link` points to a directory,
  an admitted `rm("link/", { recursive: true })` leaves the link and its
  target intact. This differs from Node on macOS, where the trailing
  slash can cause recursive removal of the target. Use `rm("link")` to
  remove the link itself. `force` tolerates a missing target.
  It does not bypass authorization or suppress errors such as `EBUSY`.

Each mutating call takes effect immediately on the executor. Keep the
observed before and after bytes, entry types, modes and absences private
to the cell until it completes. A yield keeps the journal open. On normal
completion, publish each verified operation to `mchanges`, Saved Diff
and handoffs in order, including partial effects of caught errors.
A journal flush can publish multiple records in one index update. Each
operation keeps its own receipt and change ID. Invalid evidence for one
edit does not prevent publication of valid neighbors.
Deferred `replaceText` diagnostics allow the other edits to commit.

On an uncaught exception, termination or lost host, undo unpublished
operations in reverse order on the original executor. Restore only
verified endpoints. Preserve unrelated edits and refuse conflicting or
incomplete restorations. Report an incomplete rollback and retain the
unreversed evidence if any operation cannot be undone. A complete rollback
produces a status receipt and no change IDs or completed file edits.
Other processes can see writes before rollback. Dispatching a shell call
commits prior edits before the shell runs and disables automatic rollback
for the rest of that cell.

Record actual bytes, including malformed UTF-8. Publish evidence before
its ID. The transcript lists each committed fs operation with confirmed
effects. Read its patch from the
capture, not from the draft. No-op calls create no change ID or transcript
edit. When a cell finishes with `fs` mutations, a no-op `writeFile`,
or an unchanged `replaceFile`, the `exec` output appends one receipt per
file. A changed receipt shows status, relative path, `+ins/-del`, and
changed line ranges. An unchanged receipt shows `unchanged <path>`.
Receipts contain no diff hunks or change IDs.

Workspace `.ignore` and `.gitignore` exclusions do not apply to agent
`fs` operations or Live Diff replay; every admitted `fs` effect is
captured subject to session permissions.
Rewind a followed write against
the recorded target, not a new target of a subsequently retargeted link.
Show a confirmed tree operation as one
review item, not one per leaf. A path or count is not undo data. Offer
rewind only for representations that can restore the affected bytes,
entries or modes. An fs write that changes a hard-linked file's
contents has no Revert because restoring one name would leave the
others changed. Do not present a partial restore as undo.
For complete records, keep the existing [rewind behavior](../guide/sessions.md).
Preserve unrelated edits that can be merged and stop on conflicts.

There is no per-file size cutoff for saved evidence. If a shell run or
`copyFile` replaces an eligible 4 GiB binary, retain its exact before
and after bytes. Storage failure means incomplete evidence, not an empty
change or a usable rewind.

### Agent shell runs

Pin each command's canonical launch cwd, including an explicit `workdir`,
for both endpoints. Never widen to a containing checkout. Plain directories,
worktrees and subdirectories qualify. Skip filesystem roots, home and temp
roots and their ancestors, Git administration directories and roots that
overlap session scratch or change history. Run commands even when capture
is unavailable. A shell `cd` never retargets an interval. Thread `cd(path)`
changes subsequent defaults only, requires idle commands and cells, and
works after edits.

Retain the launch directory's identity alongside absolute file targets and
applicable checkout identities. Before undo or reapply, reject a missing
or replaced directory or checkout, even if file bytes match. Preserve the
checkout checks on existing records. Legacy records without checkout
evidence remain readable but cannot authorize writes. A directory change
never rebases a target. Revert and apply records carry forward the pins
for the selected paths, including selections spanning multiple roots.
If a nested checkout is removed or replaced during a command, keep the
diff but reject writes to its paths. Unrelated paths remain reversible.
Older readers ignore these pins. Use a current reader for undo and reapply.

Keep path labels and filters relative to the checkout where available,
or to the launch directory elsewhere. A filtered mutation must not write
different targets sharing an ambiguous relative name.

Use Git's index and object store privately, outside the workspace. Keep
the user's index, objects, refs and configuration untouched. Select the
private Git paths and comparison settings independently of inherited Git
variables and configuration. For example, `core.fileMode=false` must not
hide an executable-bit change, and a configured fsmonitor must not run
for a comparison. The agent's command runs with its normal Git environment.
Capture the two endpoints as follows.

1. Before launching the command, refresh the private index from actual
   working entries and pin the resulting Git tree to the invocation.
   Reuse the private index's cached tree only after a full walk confirms
   the same paths, modes and blob IDs. Rehash ambiguous stat hits,
   including files in the index timestamp's clock tick. Include dirty
   tracked and eligible untracked files. Do not take HEAD or the staged
   index as the before-image, or inherit the user's assume-unchanged
   bits. Wait for the scan even on a cold, large checkout. Do not skip
   it on a launch-time budget. If acquisition fails, the command still
   runs with incomplete evidence.
2. At confirmed exit, refresh the index and write the after-tree. Compare
   the pinned trees in process with the semantics of
   `git diff-tree -r --raw -z --no-renames`. Stream and verify changed
   blobs for saved evidence. Overlapping commands can share the
   private store, but index refresh and tree creation must be serialized
   together. Each run retains its own before-tree until publication.

In a checkout, inherit ignore rules from the checkout down to the launch
directory without scanning sibling paths. Otherwise start at launch cwd.
Use only workspace `.ignore` and `.gitignore` files for shell evidence
exclusions, not `.git/info/exclude` or a user's global excludes file. A
linked rules file must resolve to a readable file inside the workspace; if
its rules cannot be verified, shell evidence is incomplete. Apply these
exclusions **before** reading contents, even for tracked paths. Ignored
files can still change. Omit files that enter or leave the comparison only
because the ignore rules changed. Removing `local.env` from `.gitignore`
is an edit to `.gitignore`, not creation of `local.env`. Rewind must
not delete that file. Index exact working bytes
without clean filters, EOL normalization or other attribute conversions.
These can otherwise change stored content or hide a real edit.
Use NUL-delimited paths. An incomplete scan cannot establish absence.

Include eligible working files inside nested checkouts and initialized
submodules. Keep parent exclusions in force across checkout boundaries
and also apply nested ignore files. A parent `build/` exclusion still
excludes a nested checkout's tracked `build/gen.go`. Skip Git
administration files and directories, including nested bare repositories.
Use the checkouts encountered in the scan to verify Git transitions even
when the launch directory is outside Git. Feed the individual paths to
the same private index relative to the launch cwd. A gitlink alone would
miss a dirty file when the submodule commit stays unchanged. Rewind the
recorded file change without resetting the checkout or moving its HEAD.
The comparison records file contents, executable bits and symlink
targets, not empty directories or other Unix permission changes.

Recognize Git operations separately from authored shell edits. Use command
words only to select metadata checks. For worktree add, move or removal
and HEAD updates (including cherry-pick, rebase, merge, pull, checkout,
switch, reset and revert), omit a path only when both its raw modes and
blob IDs match the Git transition for that checkout. Treat a newly
registered or removed checkout as empty on its absent side. Check for
overlapping worktree cleanup during `git branch -d`, `-D` or `--delete`
as well. Branch deletion alone explains no file changes. Keep residual
writes, including changes in the very same checkout and shell invocation.
Never exclude a directory by name or suppress an entire shell script.

A literal rebase subcommand still selects HEAD checks when an editor is
set inline or the revision comes from a variable. For example, after
`GIT_EDITOR=true git rebase "$base" && echo note > local`, keep the edit
to `local` but omit files that exactly match the rebase. Do not guess a
subcommand from a variable or skip unknown arguments to reach one.

For standalone restores, clean and stash operations without HEAD movement,
check the relevant index or stash instead. If metadata is unavailable or
does not explain a change, retain the shell evidence. Apply this before
publishing new records, not as a filter on already retained history.

Skip sockets, named pipes and devices without opening them. A special
file at either endpoint cannot prove absence. If it replaces an eligible
file or symlink at the same path, or vice versa, mark the comparison
incomplete. A special file cannot supply workspace ignore rules either.

For example, the agent previously edited `a.go`. An in-place `just fmt`
changes `a.go`, previously untouched `submodule/b.go`, and an ignored
generated file. Record the first two changes under the shell run, not
as a revision to the earlier fs receipt. Do not snapshot the ignored
file. A second run that changes nothing gets no change ID. Summarize a
bulk change as one shell operation with file detail available on demand.

Compare at completion even on nonzero exit or interruption after writes.
A yielded shell session is still running. A shutdown or kill request is
not proof of exit. Compare on confirmed exit. If exit is unconfirmed or
either scan is incomplete, do not report a complete diff. Additions and
deletions need evidence of absence as well as retained contents. Preserve
the command's exit status independently of the comparison.

This is evidence of **what changed during the run**, not proof that the
command wrote every path. Attribute the interval to the agent shell run
even if a concurrent editor or another command changed a listed path.
Overlapping intervals can therefore record the same change.
Do not infer exclusive authorship or let rewind blindly overwrite
subsequent edits. A shell comparison is a completed change record, not
token-stream Live Diff.

### Live Diff during generation

While model source arrives, play provisional JS against a private
in-memory filesystem and diff the resulting target buffers. Use the same
JS engine as the real cell. There is no interpreter for edit intent, no
list of recognized regexes or string methods, and no interception of
`String.prototype.replace`.

In the example above, let `settings.ini` contain `mode=off` followed by
`workers=2`. The source ends partway through the replacement string.

```text
await utils.replaceFile("settings.ini", "mode=off", "mode=ma
```

That is not yet an executable JS call. For a preview, close the string and
open delimiters with `");` in a disposable copy of the source. The preview
`readFile` returns the baseline. V8 applies the literal replacement and
writes the resulting string to the in-memory target. Comparing that target
with its baseline gives the first frame.

```diff
-mode=off
+mode=ma
```

On the next source delta, discard the synthetic ending and play the
longer prefix from the same baseline. With `nual` received, the same row
now shows `+mode=manual`. Neither frame deletes `workers=2` or changes
the real file. Keep an unfinished write's unknown tail open, including
when the data is computed. If the data so far is `"title=" + "ne`, show
the growing title, not a deletion of the rest of the baseline. A
synthetic closing quote does not establish the end of the file.

**Replay boundary.** Use a fresh or reset preview isolate, not another
evaluation in the live cell. Resolve permitted reads once per target
into a consistent preview baseline. Apply the selected permission profile to
observation and overlay writes. Direct filesystem mutators to the overlay.
A draft can also read one bounded, versioned snapshot of committed values from
its own code-mode session through `load`. Replays keep that snapshot even if
another cell commits new values. A missing key in an acquired snapshot returns
`undefined`. An unavailable snapshot stops replay at `load`, and `store`
always stops replay. No shell, tools, network, live cell state, approval prompts
or durable evidence are available to replay. Stop at the first unavailable
call or value. Keep writes already reached in this revision visible. Do
not return a placeholder or throw into the cell. Either could make its
success or error path show a write that was never reached. Only the
unmodified, completed cell executes with real capabilities, once.
End replay before dispatch. Execution reads the current committed values
as usual.

**Prefix boundary.** Syntax completion may close an open literal or
delimiter. It must not invent data, a missing operand or a branch choice.
Feed the preview evaluator at expression boundaries during generation.
Play the runnable prefix in its enclosing JS context. Do not independently
execute an inner expression from a branch the program has not taken.
Use provisional closing syntax between real boundaries, as above. Admit
each resolved target on its first visible partial content change. Its
projected text must differ from both the preceding overlay and the
original baseline. A completed data expression alone cannot open a
preview, even while the call remains open. Keep complete operations
such as renames and one-shot replacements in the overlay for later JS.
An unfinished `fs.rm("src-o` is not a removal. Do not complete a path,
mode or flag to manufacture an effect.
A literal, template or string expression can grow provisionally, including
an unfinished string argument to a built-in function. When a user-defined
function takes the unfinished argument, wait for the real expression
boundary. For example, do not predict `short` or `long` from a helper
testing an unfinished string's length.
Wait through incomplete escapes. A computed string that has not reached
an overlay target is not a file change. If later tokens invalidate an
earlier draft, withdraw or replace it. Arbitrary JS remains valid for
the real run, even when it yields no streamable preview. An applied diff
or an animation replayed after completion does not count as Live Diff.

**Delivery and cost.** Keep state local to the originating thread, turn
and cell. Coalesce source chunks, bound replay time and memory, cancel
superseded attempts, and publish only the latest revision. A long
single-line edit should visibly advance before its closing quote or
newline. Show one evolving diff per target, from its baseline to its
current overlay contents. If a cell changes a file from 0 to 1 and then
to 2, update the draft from 0 → 1 to 0 → 2. The real writes remain
distinct operations. Keep an admitted change visible across later
expressions. Drop reverted or invalidated targets immediately.

Both clients consume the same provisional hunks. When the matching
`exec` finishes generating, confirm any unsampled suffix within a bounded
replay budget. Send surviving targets in one final nonempty
`item/fileChange/patchUpdated` with `complete: true`. A client may briefly
hold an already visible preview. If no target survives, replay fails,
or generation is cancelled or superseded, withdraw any visible draft
with an empty update. Send nothing for an unseen draft. These frames use
the outer call ID. Completion says nothing about eventual JS success.
Failure, cancellation or a superseded preview creates no receipt.
Only real effects are eligible for Saved Diff and rewind.

**Acceptance.** Stall model output twice inside the example's string.
Both terminal and browser must show the shorter, then the longer prefix
while the file and Saved Diff remain unchanged. Check the untouched second
line. Finish the write expression and stall inside a subsequent statement
in the same cell. The first write must already be visible, without any
real dispatch. Shell commands, atomic renames and one-shot replacements
must never open a preview. On cancellation before dispatch, the draft
disappears. On success, record only the actual write. Also exercise a long
literal overwrite, a cell that needs a shell result, and two writes to one
target.
An unavailable dependency must not cause replay to run the shell.

### Recursive removal authorization

For recursive directory removal, classify the target **before** deleting
anything. The local roots are the executor's turn cwd and real
`$SESSION_TMP`, not the shell workdir. Compare canonical directory paths
by component, not by string prefix. Resolve the local roots and home on
the executor, not from model arguments or a shell's mutable environment.
A symlinked parent or `..` cannot turn an external tree into a local one.
Hold the reviewed directory open across approval, traverse through its
handle and reject any detected substitution. Recheck the identity of the
final name before removing the empty directory. On systems with
name-based removal, a concurrent rename after that check can cause an
empty replacement directory to be removed, but not its contents.
If the executor cannot open a directory that requires review, removal
fails before approval. On macOS this can happen with a mode-`000`
directory even if its parent would allow removing it.

Apply the first matching rule. “Allow” here does not elevate filesystem
permissions.

1. Reject the filesystem namespace root (`/`) or the user's home,
   including aliases of those directories and a tree whose removal
   would delete home. Neither reviewer nor user can override this.
   A separately mounted volume root is not a hard reject merely because
   it is a mountpoint.
2. Allow the cwd or real session temp, and directories beneath either
   reached without crossing another mount. Either local root can itself
   be on a mounted volume.
3. For every other target, require auto-review, including under YOLO.

| Auto-review | Effective session mode | Decision |
| --- | --- | --- |
| Rejects | Any | Reject; never prompt. |
| Passes | YOLO | Allow. |
| Passes | Not YOLO, not user approval | Allow. |
| Passes | Not YOLO, user approval | Escalate; allow only on user approval. |

With approval policy `never`, a passing auto-review does not prompt,
even in a workspace-write session. The user prompt confirms removal
within existing permissions. It does not request sandbox escalation.

A missing decision is not a pass. A trusted root that cannot be resolved
does not confer a local exemption. The home prohibition is on deleting
home itself, not on deleting every directory below it. For example, with
cwd `/home/dev/project`, deleting `tmp` is local. Deleting the sibling
`/home/dev/project-old` requires auto-review even under YOLO.
Deleting `/home/dev` is always rejected.

Once admitted, use Node's recursive removal behavior, not a shell
`rm -rf`. On Linux, if `build/` contains an ordinary file and a mounted
`cache/`, Node can delete the ordinary file and reject with `EBUSY`
at the mountpoint without deleting the mounted contents. Do not promise
all-or-nothing removal. Naming `build/cache/old` directly is different.
Removing it changes the mounted tree and requires external review if the
path crossed the mount from a local root, even on the same device.
