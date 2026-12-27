package launch

import (
	json "encoding/json/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/codexbinding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestDirectQueuedDraftPreservesBinaryUntilMarkerRemoved(t *testing.T) {
	raw := []byte(`[
		{"type":"text","text":"see [File a.mov]","text_elements":[{"byteRange":{"start":4,"end":16},"placeholder":"[File a.mov]"}]},
		{"type":"file","name":"a.mov","url":"data:video/quicktime;base64,AP8B"}
	]`)
	draft, err := directQueuedDraft(raw)
	if err != nil {
		t.Fatal(err)
	}
	var editor composer.Editor
	editor.Restore(draft)
	got := codexbinding.Input(editor.Draft)
	if len(got) != 2 || got[0]["text"] != "see [File a.mov]" || got[1]["type"] != "file" || got[1]["name"] != "a.mov" || got[1]["url"] != "data:video/quicktime;base64,AP8B" {
		t.Fatalf("restored input: %+v", got)
	}
	editor.Draft.Remove(4, 16)
	if got := codexbinding.Input(editor.Draft); len(got) != 1 || got[0]["text"] != "see " {
		t.Fatalf("attachment survived marker deletion: %+v", got)
	}
}

func TestDirectQueuedDraftRehydratesSelectionsAcrossRestore(t *testing.T) {
	diagnostic := "exec script failed: SyntaxError: Unexpected token '{'"
	multiline := "first line\nsecond line"
	var original composer.Editor
	if err := original.InsertSelection("message", diagnostic, "", nil); err != nil {
		t.Fatal(err)
	}
	original.InsertText("what is this and ")
	if err := original.InsertSelection("message", multiline, "", nil); err != nil {
		t.Fatal(err)
	}
	input := codexbinding.Input(original.Draft.Trimmed())
	raw, err := json.Marshal(input)
	if err != nil {
		t.Fatal(err)
	}

	restored, err := directQueuedDraft(raw)
	if err != nil {
		t.Fatalf("directQueuedDraft: %v", err)
	}
	var editor composer.Editor
	editor.Restore(restored)
	if err := editor.Draft.ValidateSelections(); err != nil {
		t.Fatalf("ValidateSelections after Restore: %v", err)
	}
	if len(editor.Selections) != 2 {
		t.Fatalf("len(editor.Selections) = %d, want 2: %+v", len(editor.Selections), editor.Selections)
	}
	if editor.Selections[0].Text != diagnostic || editor.Selections[1].Text != multiline {
		t.Fatalf("unexpected restored selections: %+v", editor.Selections)
	}
	reencoded := codexbinding.Input(editor.Draft.Trimmed())
	reencodedJSON, err := json.Marshal(reencoded)
	if err != nil {
		t.Fatal(err)
	}
	wire := string(reencodedJSON)
	if !strings.Contains(wire, "User selections:") || !strings.Contains(wire, diagnostic) || !strings.Contains(wire, "second line") {
		t.Fatalf("re-encoded queued draft dropped selections: %s", wire)
	}
}

func TestDirectQueuedDraftRehydratesWebUISelectionWithoutTextElements(t *testing.T) {
	input := []map[string]any{
		{"type": "text", "text": "[Selected dialog] explain this", "text_elements": []any{}},
		{"type": "text", "text": composer.UserSelectionsPrefix + "- dialog (src/app.ts):\n  ```\n  const x = 1;\n  ```", "text_elements": []any{}},
	}
	raw, err := json.Marshal(input)
	if err != nil {
		t.Fatal(err)
	}
	restored, err := directQueuedDraft(raw)
	if err != nil {
		t.Fatalf("directQueuedDraft: %v", err)
	}
	var editor composer.Editor
	editor.Restore(restored)
	if err := editor.Draft.ValidateSelections(); err != nil {
		t.Fatalf("ValidateSelections: %v", err)
	}
	if len(editor.Selections) != 1 || editor.Selections[0].Text != "const x = 1;" || editor.Selections[0].Source != "src/app.ts" {
		t.Fatalf("unexpected WebUI selection restore: %+v", editor.Selections)
	}
}
