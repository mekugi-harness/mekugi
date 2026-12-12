package launch

import (
	"encoding/json/jsontext"
	"slices"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestUISnapshotNativeAttachmentDetails(t *testing.T) {
	const gif = "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw=="
	const item = `{"type":"functionCallOutput","id":"source","namespace":"context","name":"attachments",
  "output":[{"type":"input_text","text":"skip café-tail"},{"type":"input_image","image_url":"data:image/gif;base64,` + gif + `","detail":"low"},{"type":"input_image","file_id":"expired-id"},{"type":"input_image","image_url":"/outside/not-a-source"}],
  "sourceReceipts":[
    {"reference":"@note","content":{"type":"output","part":0,"start":5,"end":10}},
    {"reference":"@note","content":{"type":"output","part":0,"start":11,"end":15}},
    {"reference":"pixel.gif","content":{"type":"image","part":1}},
    {"reference":"expired","content":{"type":"image","part":2}},
    {"reference":"path","content":{"type":"image","part":3}},
    {"reference":"split","content":{"type":"output","part":0,"start":9,"end":10}},
    {"reference":"empty","content":{"type":"output","part":0,"start":0,"end":0}},
    {"reference":"missing","diagnostic":"File not found."}
  ]}`
	f := newNativeParitySnapshot(t)
	inspect := func(f *nativeParitySnapshot, replay bool) {
		t.Helper()
		frame := f.await(func(ev sessionapi.NativeEvent) bool {
			return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 && ev.Frame.Main.Entries[0].Restored == replay
		})
		entry := frame.Frame.Main.Entries[0]
		if entry.Kind != "attachments" || len(entry.Values) != 8 || entry.Values[0].AttachmentID == entry.Values[1].AttachmentID {
			t.Fatal("missing or ambiguous attachment rows")
		}
		for _, value := range entry.Values {
			if len(value.Tail) != 0 || value.Body != "" || value.DetailCode != "" {
				t.Fatal("feed duplicated source content")
			}
		}
		if _, err := f.conn.Send(f.ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{Source: entry.Seq, Displayed: sessionpresentation.Thread{ID: "other"}}}); err == nil {
			t.Fatal("attachment was readable from another thread")
		}
		f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{Source: entry.Seq, Operation: 2}})
		ev := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Details != nil && ev.Frame.Details.Output != nil })
		details := ev.Frame.Details
		if len(details.View.Pages) != 8 || details.Selected != details.View.Pages[1].ID || !slices.Equal(details.Output.View.Lines, []string{"tail"}) {
			t.Fatal("wrong repeated attachment selected")
		}
		if replay {
			f.rows(ev, 86, 17)
		} else {
			f.assert("attachment-details", ev, 86, 17)
			// Inspecting a started event must still work after the same item settles.
			f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn","item":`+item+`}`)
			f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 && ev.Frame.Main.Entries[0].ItemComplete
			})
		}
		for index, expected := range []string{"café", "tail", "image/gif · low", "Attachment content unavailable.", "Attachment content unavailable.", "Attachment content unavailable.", "Empty attachment (0 bytes).", "Attachment content unavailable."} {
			page := details.View.Pages[index]
			f.send(sessionapi.NativeOperation{DetailOutput: &sessionpresentation.DetailOutputRequest{ID: details.View.ID, Page: page.ID, Version: page.OutputVersion}})
			next := f.await(func(ev sessionapi.NativeEvent) bool {
				return ev.Frame.Details != nil && ev.Frame.Details.Output != nil && ev.Frame.Details.Output.Page == page.ID
			})
			output := next.Frame.Details.Output
			if !slices.Equal(output.View.Lines, []string{expected}) || len(page.Targets) != 0 {
				t.Fatalf("attachment %d: %q", index, output.View.Lines)
			}
			if index == 2 {
				if output.InlineImage != gif {
					t.Fatal("image data missing")
				}
				var previews imagePreviews
				previews.reset()
				defer previews.close()
				dialog := f.client.renderer.terminal.Dialog
				dialog.ShowPage(index)
				f.rows(next, 86, 17)
				previews.dialog = dialog.ImageSource()
				if previews.dialog.Inline == nil || *previews.dialog.Inline != gif || previews.dialog.Path != "" {
					t.Fatal("dialog did not select the retained image")
				}
				dialog.ShowPage(index + 1)
				if dialog.ImageSource().Inline != nil {
					t.Fatal("expired file borrowed the previous tab's image")
				}
				previews.request(f.ctx, terminalsession.SourceContext{}, []terminalui.ImageSource{previews.dialog})
				select {
				case result := <-previews.results:
					previews.finish(result)
					if result.preview == nil || result.preview.Pixels.Bounds().Dx() != 1 {
						t.Fatal("image preview unavailable")
					}
				case <-f.ctx.Done():
					t.Fatal(f.ctx.Err())
				}
			} else if output.InlineImage != "" {
				t.Fatal("another attachment's image was reused")
			}
		}
	}
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn","item":`+item+`}`)
	inspect(f, false)
	f.server.mu.Lock()
	f.server.overrides["thread/resume"] = func(jsontext.Value) any {
		return jsontext.Value(`{"thread":{"id":"thr-main","cwd":"/tmp/ws","name":"Direct Session","turns":[{"id":"turn","status":"completed","items":[` + item + `]}]}}`)
	}
	f.server.overrides["thread/read"] = f.server.overrides["thread/resume"]
	f.server.mu.Unlock()
	if err := f.conn.Close(); err != nil {
		t.Fatal(err)
	}
	inspect(openNativeParitySnapshot(t, f.server, f.socket, "thr-main"), true)
}

func TestNativeAttachmentUnavailableAndReload(t *testing.T) {
	const reset = `{"type":"contextCompaction","id":"reload","summaryFree":true,
  "sourceAcquisition":{"purpose":"reload","sources":[
    {"reference":"@first","kind":"file","success":true,"content":{"type":"preview","text":"original","bytes":8}},
    {"reference":"@second","kind":"file","success":true,"content":{"type":"preview","text":"earlier","bytes":42}}
  ]}}`
	for _, tc := range []struct {
		name, item, expected string
		operation            int
	}{
		{"legacy", `{"type":"functionCallOutput","id":"legacy","namespace":"context","name":"preload","output":"unassociated","sourceReceipts":[{"reference":"$skill"}]}`, "Attachment content unavailable.", 1},
		{"invalid", `{"type":"functionCallOutput","id":"invalid","namespace":"context","name":"attachments","output":"unassociated"}`, "Attachment content unavailable.", 1},
		{"text", `{"type":"functionCallOutput","id":"file","namespace":"context","name":"attachments","output":"α saved","sourceReceipts":[{"reference":"@file","content":{"type":"output","part":null,"start":3,"end":8}}]}`, "saved", 1},
		{"reload", reset, "earlier\n[Preview · 7 of 42 bytes]", 3},
		{"refreshed", reset, "original", 2},
		{"mail", `{"type":"agentMail","id":"mail","kind":"message","sender":"/root/worker","recipient":"/root","text":"Read this","sourceReceipts":[{"reference":"@note","content":{"type":"preview","text":"note","bytes":4}}]}`, "note", 2},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := newNativeParitySnapshot(t)
			f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn","item":`+tc.item+`}`)
			frame := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 })
			if tc.name == "refreshed" {
				f.server.mu.Lock()
				f.server.overrides["thread/read"] = func(jsontext.Value) any {
					return jsontext.Value(`{"thread":{"id":"thr-main","turns":[{"id":"turn","status":"completed","items":[` + tc.item + `]}]}}`)
				}
				f.server.mu.Unlock()
				f.conn.reloadThreadTranscript(f.ctx, "thr-main")
				frame = f.await(func(ev sessionapi.NativeEvent) bool {
					return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 1 && ev.Frame.Main.Entries[0].Restored
				})
			}
			f.rows(frame, 86, 17)
			view := f.client.renderer.terminal.Transcript
			var request sessionapi.NativeDetailRequest
			for row, snippet := range view.FeedSnippets {
				if block, ok := view.SnippetBlock(snippet); ok && block.AttachmentID != "" && block.Operation == tc.operation {
					view.PointSnippet('\r', view.FeedTop+row, view.FeedLeft)
					request = f.client.buildTranscriptDetailRequest(view, "thr-main", view.Opening, false)
					break
				}
			}
			if request.Source != frame.Frame.Main.Entries[0].Seq || request.Operation != tc.operation {
				t.Fatalf("attachment row did not select its own operation: %+v", request)
			}
			f.send(sessionapi.NativeOperation{Details: &request})
			details := f.await(func(ev sessionapi.NativeEvent) bool { return ev.Frame.Details != nil }).Frame.Details
			if details.Output == nil || strings.Join(details.Output.View.Lines, "\n") != tc.expected {
				t.Fatalf("unexpected details: %+v", details.Output)
			}
		})
	}
}
