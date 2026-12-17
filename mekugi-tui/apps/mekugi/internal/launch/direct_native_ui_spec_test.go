package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

const inlineEditItem = `{"type":"fileChange","id":"edit","status":"completed","changes":[
	{"path":"notes.json","kind":{"type":"update"},"diff":"@@ -1 +1 @@\n-old\n+new\n","uiSpec":{
		"version":1,"root":"card","state":{"selected":false},"elements":{
			"card":{"type":"Card","props":{"title":"Release checks","subtitle":"Local verification","status":"active","badge":"4 tasks"},"children":["list","meta","note","info","table","more","chart"]},
			"list":{"type":"Checklist","props":{},"children":["one","two","three","four"]},
			"one":{"type":"CheckItem","props":{"id":"build","index":1,"label":"Build","status":"done"},"children":["proof"]},
			"proof":{"type":"Text","props":{"body":"Artifacts verified"}},
			"two":{"type":"CheckItem","props":{"index":2,"label":"Verify retained edits on reconnect and compare against the original source","status":"active","detail":"Check both clients."}},
			"three":{"type":"CheckItem","props":{"index":3,"label":"Publish","status":"blocked"}},
			"four":{"type":"CheckItem","props":{"index":4,"label":"Review","status":"pending"}},
			"meta":{"type":"Stack","props":{"direction":"horizontal","gap":2},"children":["badge","text"]},
			"badge":{"type":"Badge","props":{"label":"Preview","tone":"success"}},
			"text":{"type":"Text","props":{"body":"local only","muted":true,"mono":true}},
			"note":{"type":"Callout","props":{"tone":"warn","title":"Not deployed","body":"Waiting for review."}},
			"info":{"type":"KeyValue","props":{"rows":[{"key":"Platform","value":"Linux"}]}},
			"table":{"type":"Table","props":{"columns":["Check","Result"],"rows":[["Build","OK"],["Snapshot","Pending"]]}},
			"more":{"type":"Collapsible","props":{"label":"Details","defaultOpen":false},"children":["details"]},
			"details":{"type":"Text","props":{"body":"Expanded notes"}},
			"chart":{"type":"Chart","props":{"title":"Test timings","rows":{"future":true}}}
		}
	}}
]}`

func TestNativeAuthoredVisualizationLiveAndRetained(t *testing.T) {
	f := newNativeParitySnapshot(t)
	var bars []map[string]any
	var lines []string
	for i := 1; i <= 12; i++ {
		label := fmt.Sprintf("Package %02d / validation across supported architectures", i)
		if i == 12 {
			label = "Last suite"
		}
		bars = append(bars, map[string]any{"label": label, "value": i})
		lines = append(lines, fmt.Sprintf("%s: %d", label, i))
	}
	spec, err := json.Marshal(map[string]any{
		"version": 1, "root": "chart", "fallbackText": "Checks passed · " + strings.Join(lines, ", "),
		"elements": map[string]any{
			"chart": map[string]any{"type": "BarChart", "props": map[string]any{"title": "Checks passed", "rows": bars}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	wire, err := json.Marshal(map[string]any{
		"type": "functionCallOutput", "id": "code-mode-visualization:call",
		"name": "exec", "namespace": "functions", "output": string(spec),
	})
	if err != nil {
		t.Fatal(err)
	}
	item := string(wire)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":`+item+`}`)
	live := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	f.conn.mu.Lock()
	f.conn.hydrateThreadTurnsLocked("thr-main", []directWireTurn{{ID: "turn-1", Items: []jsontext.Value{jsontext.Value(item)}}})
	retained := f.conn.buildEventLocked()
	f.conn.mu.Unlock()
	for _, frame := range []sessionapi.NativeEvent{live, retained} {
		view := terminalview.NewView()
		view.Conversation = true
		view.Update(frame.Frame.Main, terminalview.Display{})
		feed := view.RenderConversation(76)
		screen := ansi.Strip(strings.Join(feed.Lines, "\n"))
		if strings.Count(screen, "[WebUI] Checks passed") != 1 || !strings.Contains(screen, "Last suite: 12") || strings.Contains(screen, "fallbackText") {
			t.Fatalf("expected one complete terminal summary and no wire JSON:\n%s", screen)
		}
	}
}

func TestNativeRichVisualIsNotHiddenInTerminal(t *testing.T) {
	for _, tc := range []struct{ kind, label, extra string }{
		{"FlowDiagram", "Flow diagram", `"layers":[[{"id":"a","label":"Client"}],[{"id":"b","label":"Runtime"}]],"links":[{"from":"a","to":"b"}]`},
		{"LineChart", "Line chart", `"labels":["First","Last"],"series":[{"label":"Requests","values":[1,2]}]`},
	} {
		t.Run(tc.kind, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			spec := fmt.Sprintf(`{"version":1,"root":"view","fallbackText":"The client reaches the runtime.","elements":{"view":{"type":%q,"props":{"title":"Session overview",%s}}}}`, tc.kind, tc.extra)
			item := fmt.Sprintf(`{"type":"functionCallOutput","id":"code-mode-visualization:call","name":"exec","namespace":"functions","output":%q}`, spec)
			f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":`+item+`}`)
			live := f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
			})
			f.conn.mu.Lock()
			f.conn.hydrateThreadTurnsLocked("thr-main", []directWireTurn{{ID: "turn-1", Items: []jsontext.Value{jsontext.Value(item)}}})
			retained := f.conn.buildEventLocked()
			f.conn.mu.Unlock()
			for _, frame := range []sessionapi.NativeEvent{live, retained} {
				for _, width := range []int{42, 76} {
					view := terminalview.NewView()
					view.Conversation = true
					view.Update(frame.Frame.Main, terminalview.Display{})
					feed := view.RenderConversation(width)
					screen := ansi.Strip(strings.Join(feed.Lines, "\n"))
					visible := strings.Join(strings.Fields(strings.ReplaceAll(screen, "│", "")), " ")
					for _, expected := range []string{
						"[WebUI] " + tc.label + ": Session overview",
						"This visual is not available in the terminal. Open this thread in WebUI.",
						"The client reaches the runtime.",
					} {
						if !strings.Contains(visible, expected) {
							t.Fatalf("width %d missing %q:\n%s", width, expected, screen)
						}
					}
					if strings.Count(visible, "[WebUI]") != 1 || strings.Contains(visible, "fallbackText") {
						t.Fatalf("expected one notice and no raw payload:\n%s", visible)
					}
				}
			}
		})
	}
}

func TestUISnapshotNativeInlineUICatalog(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":`+inlineEditItem+`}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	f.assert("inline-ui", ev, 72, 32)
}

func TestNativeInlineUIItemAndReceipt(t *testing.T) {
	f := newNativeParitySnapshot(t)
	// Receipt may precede replay or arrive after a completed item. Both
	// describe the same edit, not a second copy of the card or diff.
	f.server.mu.Lock()
	f.server.overrides["thread/changes/read"] = func(raw jsontext.Value) any {
		if !strings.Contains(string(raw), "receiptItemIds") {
			return map[string]any{}
		}
		return jsontext.Value(`{"changes":[{"changeId":"c","itemId":"edit","threadId":"thr-main","turnId":"turn-1","workspace":"/tmp/ws"}],
			"files":[{"absolutePath":"/tmp/ws/notes.json","changeIds":["c"],"status":"M","uiSpec":{
				"version":1,"root":"summary","elements":{"summary":{"type":"Text","props":{"body":"Receipt only"}}}
			}}]}`)
	}
	f.server.mu.Unlock()
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":`+inlineEditItem+`}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1
	})
	check := func(ev sessionapi.NativeEvent, expected string) {
		t.Helper()
		edits := ev.Frame.Main.Entries[0].Values
		path := "notes.json"
		if expected == "Receipt only" {
			path = "/tmp/ws/notes.json"
		}
		if len(edits) != 1 || expected != "Receipt only" && !strings.Contains(edits[0].Code, "+new") {
			t.Fatalf("original edit lost: %+v", edits)
		}
		v := terminalview.NewView()
		v.Conversation = true
		v.Update(ev.Frame.Main, terminalview.Display{})
		feed := v.RenderConversation(48)
		text := ansi.Strip(strings.Join(feed.Lines, "\n"))
		if strings.Count(text, expected) != 1 {
			t.Fatalf("expected one %q:\n%s", expected, text)
		}
		for i, line := range feed.Lines {
			if strings.Contains(ansi.Strip(line), expected) && (feed.Snippets[i].Block != terminalview.EditNavigationSnippet || feed.Snippets[i].Path != path) {
				t.Fatalf("card row no longer opens the edit: %+v", feed.Snippets[i])
			}
		}
		if expected == "Release checks" {
			v.Expansion = 2
			if !strings.Contains(ansi.Strip(strings.Join(v.RenderConversation(48).Lines, "\n")), "Expanded notes") {
				t.Fatal("expanded view did not disclose card details")
			}
		}
	}
	check(ev, "Release checks")
	f.conn.mu.Lock()
	revision := ev.Frame.Main.Entries[0].Revision
	_, ready := f.conn.editReceipts[nativeEditItem{"thr-main", "turn-1", "edit"}]
	f.conn.mu.Unlock()
	if !ready {
		f.await(func(event sessionapi.NativeEvent) bool {
			return event.Frame.Main != nil && len(event.Frame.Main.Entries) > 0 && event.Frame.Main.Entries[0].Revision > revision
		})
	}
	for _, test := range []struct{ item, expected string }{
		{inlineEditItem, "Release checks"},
		{`{"type":"fileChange","id":"edit","status":"completed","changes":[]}`, "Receipt only"},
	} {
		f.conn.mu.Lock()
		f.conn.hydrateThreadTurnsLocked("thr-main", []directWireTurn{{ID: "turn-1", Items: []jsontext.Value{jsontext.Value(test.item)}}})
		ev := f.conn.buildEventLocked()
		f.conn.mu.Unlock()
		check(ev, test.expected)
	}
}

func TestUISnapshotNativeTaskLedger(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/changes/read"] = func(raw jsontext.Value) any {
		if !strings.Contains(string(raw), `"task-ledger:write"`) {
			return map[string]any{}
		}
		return jsontext.Value(`{"changes":[{"changeId":"c","threadId":"thr-main","turnId":"turn-1","itemId":"task-ledger:write","workspace":"/tmp/ws"}],
        "files":[{"absolutePath":"/agent-work/codex-example.json","changeIds":["c"],"status":"M","uiSpec":{
        "version":1,"root":"task","elements":{
        "task":{"type":"Card","props":{"title":"Recover offline sessions","badge":"1 of 4","status":"active","subtitle":"Keep the last thread list available offline."},"children":["lines"]},
        "lines":{"type":"Checklist","props":{},"children":["1","2","3","4"]},
        "1":{"type":"CheckItem","props":{"index":1,"label":"Restore the selected thread","status":"done"}},
        "2":{"type":"CheckItem","props":{"index":2,"label":"Replay queued changes after reconnecting to the same machine","status":"active"}},
        "3":{"type":"CheckItem","props":{"index":3,"label":"Verify on a second device","status":"blocked"}},
        "4":{"type":"CheckItem","props":{"index":4,"label":"Publish the release","status":"pending"}}
        }}}]}`)
	}
	f.server.mu.Unlock()
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{"type":"commandExecution","id":"write","command":"python update.py","status":"completed","exitCode":0,"aggregatedOutput":""}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{"type":"fileChange","id":"task-ledger:write","status":"completed","changes":[]}}`)
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 && len(ev.Frame.Main.Entries[0].Values) == 1 && ev.Frame.Main.Entries[0].Values[0].InlineOnly
	})
	f.assert("task-ledger", ev, 54, 23)
	view := terminalview.NewView()
	view.Conversation = true
	view.Update(ev.Frame.Main, terminalview.Display{})
	feed := view.RenderConversation(48)
	navigable := false
	for i, line := range feed.Lines {
		if strings.Contains(ansi.Strip(line), "Recover offline sessions") {
			navigable = feed.Snippets[i].Block == terminalview.EditNavigationSnippet && feed.Snippets[i].Path == "/agent-work/codex-example.json"
		}
	}
	if !navigable {
		t.Fatalf("task card no longer opens the edit: %v", feed.Lines)
	}
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{"type":"fileChange","id":"task-ledger:gone","status":"completed","changes":[]}}`)
	ev = f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2 && len(ev.Frame.Main.Entries[1].Values) == 1 && ev.Frame.Main.Entries[1].Values[0].Verb == "Task history expired"
	})
	view.Update(ev.Frame.Main, terminalview.Display{})
	if text := ansi.Strip(strings.Join(view.RenderConversation(48).Lines, "\n")); !strings.Contains(text, "Task history expired") {
		t.Fatalf("missing expired task notice:\n%s", text)
	}

	// Replaying a command with its matching receipt must not swallow its
	// output or exit failure behind the card.
	for _, item := range []string{
		`{"type":"commandExecution","id":"write","command":"python update.py","status":"failed","exitCode":9,"aggregatedOutput":""}`,
		`{"type":"commandExecution","id":"write","command":"python update.py","status":"completed","exitCode":0,"aggregatedOutput":"updated"}`,
	} {
		f.conn.mu.Lock()
		f.conn.hydrateThreadTurnsLocked("thr-main", []directWireTurn{{ID: "turn-1", Items: []jsontext.Value{
			jsontext.Value(item), jsontext.Value(`{"type":"fileChange","id":"task-ledger:write","status":"completed","changes":[]}`),
		}}})
		ev = f.conn.buildEventLocked()
		f.conn.mu.Unlock()
		if len(ev.Frame.Main.Entries) != 2 || !ev.Frame.Main.Entries[1].Values[0].InlineOnly {
			t.Fatalf("command not retained with task card: %s: %+v", item, ev.Frame.Main.Entries)
		}
	}
}
