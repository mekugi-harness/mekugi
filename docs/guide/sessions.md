# Sessions and recovery

Resume, branch and rewind conversations, and understand compaction and retained storage.

An empty transcript is a draft, not a session. A session starts once you send
the first message and Codex saves it. Mekugi does not assign a session ID to a
draft; any native thread ID that stock Codex already assigned stays unchanged.

## Resume

`resume THREAD_ID` attaches to a saved thread if it is still running on the
local server, or restores its session otherwise. `resume --last` selects the latest
saved session; bare `resume` opens the
workspace picker. Type to search, Tab for all workspaces, Enter to resume. Inside an
idle session, `/resume` opens the picker or `/resume THREAD_ID` switches directly. Saved
model/effort/tier, layout, roster, child history, and retained Diff return; explicit
`-m`/`-c` overrides named settings. Drafts, selections, filters, and scroll positions do
not return.

[Gemini Web](remote.md#gemini-web) resumes on the bound Google account.
It supports summary-free reset but cannot fork, open side threads or
rewind a remote conversation.

For a one-time follow-up, ask the agent to check back later. For example,
“Check the SSD metrics again in 24 hours and compare them with today.”
In saved main conversations, the agent can wait for the check without
ending the turn. You can close the UI. Sending a message interrupts the
wait, but the reminder still applies. If the original wait has ended or
the daemon restarted, the daemon follows up when the conversation is idle
using its existing permissions. It checks overdue reminders on startup.
Archiving the conversation cancels pending reminders.

When the agent waits for several commands, it can act on a failure
without waiting for the rest. Other commands keep running. With an
explicit deadline, the agent waits until all selected commands finish,
you send a message or the deadline arrives. The deadline limits the
wait, not the process. There is no later alarm. Unlike a reminder, a
running shell does not survive daemon shutdown.

In the Web UI sidebar,
a moon counts down to the next wake-up while the thread is sleeping.
“Due” means the scheduled time has arrived but the turn hasn't started.
The composer shows “Sleeping until” with the local wake time. You can
still send messages. The transcript records both the scheduled time
and when the agent actually wakes, with the reminder label if supplied.

`/fork` asks Codex to branch the conversation and switches to the new thread
if Codex accepts it. With `/fork PROMPT`, the trailing text is sent to the
new thread. The original stays resumable. A failed fork keeps the original
session usable.

## Rewind

`/rewind` opens a restore-point dialog in the terminal and browser while idle,
after the first user turn. It lists turn starts and mid-turn steered messages.
Select a point to remove it and all later conversation from the same session,
keeping current settings and pending input. It requires paginated Codex
history; legacy sessions are refused before edits change.

**Keep edits** (the default) rewinds only the conversation. **Revert edits**
also undoes eligible [recorded changes](agent-tools.md#captured-changes)
from the selected point onward, including descendant agents' changes.
For example, if the agent edits a file and then runs a formatter in a
Git worktree, Revert can undo both records.
It does not restore the entire workspace to an earlier state.

Without eligible edits, only Keep is available. Incomplete undo evidence
also disables Revert. For example, overwriting a hard-linked file or an
incomplete shell capture cannot be fully undone. Revert preserves unrelated edits
when they can be merged and stops on conflicts. Keep remains available.
If history replacement fails after file undo, the server attempts to
restore the pre-undo files and reports any conflict. Recorded changes,
reversals, and output remain available for review.

Rewind keeps the session identity and descendants. Codex reloads the caller's
runtime, so its process handles may stop working. No saved branch or archive
confirmation is created.

## Compaction and recovery

In the terminal or browser, submit `/compact` with Enter to compact the selected
thread now. If work is active, Enter interrupts it first. With the command in
the composer, press Tab during active work to queue it without interrupting.
After a successful busy-thread compact, waiting drafts take precedence.
If none are waiting, the thread continues without adding a user message.

Manual `/compact`, context-full compaction and agent checkpoints reset Codex
context without generating a handover summary. Agents may select files, line ranges,
skills and captured-change IDs through native `functions.new_context`, or recover
needed facts through ordinary reads after reset. Requested resets are not vetoed
by a cost estimate. `wait_agent` has no reset or reload fields. Use standalone
`functions.new_context` for checkpoints; same-cell reset-and-wait ordering is not
established, so a reset acknowledgement is not proof that reset has finished.

A completed reset shows how much of the effective context window was in use
just before the reset. For example, `Context reset at 60% (171300 tokens)`
means the thread used 171300 tokens of a 285000-token window. The same
measurement appears when you reopen the thread. If the window is unknown,
the label shows only the token count. Older resets without a count omit
both figures.

Summary-free resets automatically include bounded verbatim user text from
recent completed turns in the same thread, including after resume, without
requiring a reload selector. Retention supplies up to eight retained user
messages and at most 8 KiB of message text, selecting the newest entries that
fit and presenting them in order. Mixed-media turns keep their text without
the media. When at least one message is retained, the header notes if earlier,
oversized, or non-text content was omitted; if nothing eligible remains, no
prior-turn block is added. Generated summaries, contextual fragments, and async
question reply envelopes are excluded. The active turn is retained separately.

Agents can save durable state at a useful checkpoint without waiting for a
usage notice. Near a hard limit the runtime offers a checkpoint step with the
old history still available. A jump past the limit resets without waiting.
A mid-turn reset keeps the original prompt, later user instructions, and
answered async questions with their choices. Those active-turn items are not
pinned in full across future turns; once the turn completes, only bounded
verbatim user text (excluding question reply envelopes) carries into later
resets. If the retained context still reaches the hard limit, the turn
stops with an error instead of repeating tool calls. Live background shells are listed by ID with bounded command
and working-directory text. The processes themselves are not restarted.

The latest reload selection also applies to later manual and automatic resets.
Omitting `reload` keeps it; `reload:{sources:[]}` clears it. Temporary task-state
JSON is optional and read only when selected, with selected ranges and nested
references determining what is acquired.

Markdown code blocks in user and agent messages do not request files,
skills or retained changes. References outside blocks still work.

Selected reload and fresh-delegate preload text can include `@path` references to
required files, including inside JSON state. Bare paths do not trigger reads. The
selected source counts as depth 1; depth 3 is the last acquired level. References
resolve beside native source files, or from the workspace for managed skills.
Skills can select a reference such as `name/references/guide.md` instead of the
whole skill. Inside selected text, skill mentions in Markdown code spans
and code blocks stay literal. File and change references still expand there.
Unknown inline shell names and expressions like `$old` and `$props.id`
stay literal in nested text. To request a simple skill name even if it
isn't listed, select it directly, put it alone on a line or use a JSON
string entry. Skill paths and ranges still expand.
Captured diffs and unselected lines do not expand references.

Before the next model request, native reset acquires selected sources with the thread's
permissions. Failed reads stay visible without blocking the others. Codex supplies
`AGENTS.md`, so it is excluded from reload. Captured reloads survive resume and fork
without rereading merely because the thread resumes; the next reset reads current
sources. Earlier saved sessions retain their compaction summaries, available
from **Context compacted** in the transcript. See the
[compaction contract](../reference/agent-guidance.md#compaction-context) (note that stock
Codex startup still reads a caller-configured `experimental_compact_prompt_file` even though native
reset ignores it).

## Images in messages

In the browser, Markdown images appear inline. Select a local screenshot
or a link to a PNG, JPEG, GIF or WebP file to open the image viewer.
Embed an MP4 or WebM with `![Preview](demo.mp4)` to play it inline.
Select a local video link to open the player in a dialog. Playback
depends on your browser's codec support. In Codex sessions, links to
files in `SESSION_TMP` work alongside workspace links.

In ACP sessions, select a workspace file link to preview UTF-8 text
up to 8 MiB in Details. Relative paths use the session workspace.
Antigravity also supports absolute paths in the current conversation's
brain directory. Links such as `src/main.go#L12` highlight the cited line.

In ACP sessions, local images and videos must still exist in the workspace
or the current Antigravity conversation's brain directory. Remote media
remain links. ACP media previews are limited to 20 MiB each. The browser
never loads remote media directly.

In Codex sessions, the execution machine can fetch public HTTP(S)
images and videos up to 32 MiB and save copies with the session.
Selecting a remote image opens its original URL. Reopening a conversation
uses saved copies without contacting the host. An older local file can
still open if it exists. A missing remote copy leaves the link available.
Gemini uses the same saved copies for generated videos, so playback
still works after you reopen a thread or reset the conversation.

## Interactive answers

Ask “Which checks slowed down? Give me a threshold I can adjust.”
Mekugi can put a slider, count, chart and table in one answer. Moving
the slider updates the evidence locally. It sends no message, runs no
command and doesn't change the data in the saved conversation. Other
clients can explore the same answer independently. Reopening a session
starts from the recorded data and initial controls.

In the browser, Codex, AGY and Gemini can all stream these blocks. If
Gemini corrects part of its answer, the corrected text replaces the
earlier version. Reconnecting restores the latest view, not the series
of edits that produced it. If the local compiler is unavailable, you
can still read the answer and the uncompiled code.

In the terminal, press **Alt+i** to focus an interactive answer.
Use **Tab** or **Shift+Tab** to switch controls, **←** or **→** to change
a slider, **Enter** to activate a button and **Esc** to return to your draft.

In the browser, drag an overflowing figure to pan it, inspect a diagram
node or use **Expand figure** for a closer look. Saved figures and reports
stay readable without rerunning JavaScript or checking reviews.

### Composing an answer

Use prose for ordinary answers. For a visual or local interaction, an
assistant can put a `mekugi-ui` block between Markdown paragraphs. Text
can appear mid-line and controls work before the closing fence arrives.
An incomplete value stays hidden until the model finishes writing it.
Try changing the threshold while the chart is still arriving:

```mekugi-ui
const rows = [{check:"Build",change:30},{check:"Tests",change:12.5}];
const [min,setMin] = useState(10);
<Slider label="Threshold" min={0} max={50} step={5} unit="%"
        value={min} onChange={setMin}/>
const slow = rows.filter(row => row.change >= min);
<Text>{slow.length} at or above threshold</Text>
<BarChart data={slow} x="check" y="change" unit="%"/>
<Table data={slow} columns={["check","change"]}/>
```

Set `columns` to select and order the table fields. A table of record
literals follows the first record's field order, even after filtering.

Use `Tabs` or `Select` to switch views. Options can be scalars or
`{value, label}` pairs. The reader sees the label while the control
stores the value. For example, the initial tab here is **Daily totals**:

```mekugi-ui
const [tab,show]=useState("data");
const options=[{value:"data",label:"Daily totals"},
               {value:"notes",label:"Method"}];
<Stack>
  <Tabs label="View" options={options} value={tab} onChange={show}/>
  {tab==="data" ? <Metric label="Rain" value={23} unit="mm"/> :
    <Text>The gauge measures rainfall from midnight to midnight.</Text>}
</Stack>
```

Only the active branch appears. Use `null` in place of a component
to show nothing in that branch. Both branches share the declared state.

A `Card` can contain any components. Map a list to cards to let the
reader try alternatives. Here each button updates the same timeline:

```mekugi-ui
const jobs = [{name:"Standard",time:9},{name:"Parallel",time:5}];
const [time,setTime] = useState(9);
<Cards columns={2}>
  {jobs.map(job => (
    <Card title={job.name}>
      <Metric label="Build time" value={job.time} unit="min"/>
      <Button onClick={() => setTime(job.time)}>Use {job.name}</Button>
    </Card>
  ))}
</Cards>
<Timeline title="Release" unit="min" max={12}>
  <Lane label="Build"><Span start={0} end={time}/></Lane>
  <Lane label="Tests"><Span start={time} end={time+2}/></Lane>
  <Marker at={time+2} label="Ready"/>
</Timeline>
```

Declare constants before use, including between top-level components.
Expressions can use local state, arithmetic, comparisons, conditionals and bounded
`filter` or `map`. There are no imports, arbitrary functions, HTML or
tool calls. Use an explicit question for a decision, not a local button.
If the block stops early, Mekugi keeps usable components and shows
unparsed source as code. Edits are local to each client. A new client
can join a live answer but starts with the model's default values.

For formulas in prose, use `$x^2$` inline or `$$x^2$$` for display.
Inside a block, use `<Math tex="x^2" display={true}/>`. The browser
typesets supported TeX. The terminal uses Unicode where possible and
leaves unfamiliar notation readable. TeX displays a formula; compute
values with expressions.

To show data already in Code Mode, use the `ui` template tag. Bind the
data directly instead of printing and rewriting the rows:

```js
const rows = [{check: "Build", seconds: 13}];
ui`const checks = ${rows}; <Table data={checks}/>`
```

The tag emits the view and returns `undefined`. The `[figure: ui]`
receipt means the reader already has it. Don't repeat the block in the
reply. Use `text(ui.help())` for the component list,
`text(ui.help("Controls"))` for input and button examples or
`text(ui.help("Diagram"))` for a workflow with nodes and edges.
For grouped data, write child components or bind arrays. For example,
`<Lane label="Jobs" spans={spans}/>` takes an array of intervals with
`start` and `end` fields.
Each source and compiled view must fit in 64 KiB. A reply can contain
eight interactive blocks. Code Mode returns a short receipt, not the
dataset. Return facts separately if the model needs them for reasoning.

Async messages accept the same Markdown fences. Each async question
can include an interactive `body_ui` without fences. Bodies appear above
the question batch. Only complete, admitted calls can request a choice.
For a question option, `preview_ui` accepts a static block without fences
instead of a text `preview`. The source and compiled preview must
each fit in 16 KiB per option. Compiled previews across the call must total
at most 64 KiB. Choosing an option and sending an answer remain separate
actions.
