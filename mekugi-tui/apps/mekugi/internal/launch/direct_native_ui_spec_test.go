package launch

import (
	"encoding/json/jsontext"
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
