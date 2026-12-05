package attachments

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestSpillUserInputsThresholdAndPayload(t *testing.T) {
	tmpRoot := t.TempDir()
	t.Setenv("TMPDIR", tmpRoot)

	// Exactly 256 bytes stays inline.
	exact := strings.Repeat("a", LargeMessageThreshold)
	in := []map[string]any{{"type": "text", "text": exact}}
	got, spilled, err := SpillUserInputs("thr-1", in)
	if err != nil || spilled || got[0]["text"] != exact {
		t.Fatalf("256-byte input spilled=%v err=%v text=%q", spilled, err, got[0]["text"])
	}
	if _, err := os.Stat(filepath.Join(tmpRoot, "mekugi-session-thr-1")); !os.IsNotExist(err) {
		t.Fatalf("expected no session tmp dir created for 256-byte input, stat err=%v", err)
	}

	// 257 bytes spills under $SESSION_TMP/user_messages/ with exact bytes and 0600 perms.
	large := strings.Repeat("b", LargeMessageThreshold+1)
	got, spilled, err = SpillUserInputs("thr-1", []map[string]any{{"type": "text", "text": large}})
	if err != nil || !spilled {
		t.Fatalf("257-byte input spilled=%v err=%v", spilled, err)
	}
	text, _ := got[0]["text"].(string)
	ref, err := ParseReference(text)
	if err != nil || ref.Path == "" {
		t.Fatalf("expected valid @file reference, got %q (err=%v)", text, err)
	}
	wantDir := filepath.Join(tmpRoot, "mekugi-session-thr-1", UserMessagesSubdir)
	if filepath.Dir(ref.Path) != wantDir {
		t.Fatalf("spill path = %q, want under %q", ref.Path, wantDir)
	}
	data, err := os.ReadFile(ref.Path)
	if err != nil || string(data) != large {
		t.Fatalf("spill contents = %q (err=%v), want %d bytes", string(data), err, len(large))
	}
	info, err := os.Stat(ref.Path)
	if err != nil || info.Mode().Perm() != 0o600 {
		t.Fatalf("spill file perms = %o (err=%v), want 0600", info.Mode().Perm(), err)
	}

	// Multi-byte UTF-8: 86 CJK chars = 258 bytes > 256 bytes.
	cjk := strings.Repeat("漢", 86)
	_, spilled, err = SpillUserInputs("thr-1", []map[string]any{{"type": "text", "text": cjk}})
	if err != nil || !spilled {
		t.Fatalf("258-byte multi-byte UTF-8 input spilled=%v err=%v", spilled, err)
	}
}

func TestSpillUserInputsPreservesAttachmentsAndSkipsSpecialPayloads(t *testing.T) {
	tmpRoot := t.TempDir()
	t.Setenv("TMPDIR", tmpRoot)

	// Preserves explicit @file/$skill elements, standalone @file parts, non-text parts,
	// and <mekugi-file-attachments-v2> envelopes while folding selection appendix.
	body := "Inspect @main.go with $review: " + strings.Repeat("x", LargeMessageThreshold)
	sel := "\n\n---\nUser selections:\n- diff: +line"
	upload := "<mekugi-file-attachments-v2>\n[{\"name\":\"a.txt\"}]\n</mekugi-file-attachments-v2>"
	in := []map[string]any{
		{
			"type": "text",
			"text": body,
			"text_elements": []map[string]any{
				{"byteRange": map[string]int{"start": 8, "end": 16}, "placeholder": "@main.go"},
				{"byteRange": map[string]int{"start": 22, "end": 29}, "placeholder": "$review"},
			},
		},
		{"type": "text", "text": "@'notes.md'", "text_elements": []any{}},
		{"type": "localImage", "path": "/tmp/a.png"},
		{"type": "skill", "name": "review", "path": "/ws/SKILL.md"},
		{"type": "text", "text": sel},
		{"type": "text", "text": upload},
	}
	got, spilled, err := SpillUserInputs("thr-2", in)
	if err != nil || !spilled {
		t.Fatalf("expected spill, got spilled=%v err=%v", spilled, err)
	}
	if len(got) != 4 || got[1]["type"] != "localImage" || got[2]["type"] != "skill" || got[3]["text"] != upload {
		t.Fatalf("unexpected preserved parts: %#v", got)
	}
	text, _ := got[0]["text"].(string)
	fields := strings.Fields(text)
	if len(fields) != 4 || fields[1] != "@main.go" || fields[2] != "$review" || fields[3] != "@'notes.md'" {
		t.Fatalf("unexpected rewritten text %q", text)
	}
	ref, err := ParseReference(fields[0])
	if err != nil {
		t.Fatalf("invalid spill ref %q: %v", fields[0], err)
	}
	data, err := os.ReadFile(ref.Path)
	if err != nil || string(data) != body+sel {
		t.Fatalf("spilled file = %q (err=%v), want body+selection", string(data), err)
	}

	// Short user text + large selection appendix stays inline.
	shortWithSel := []map[string]any{
		{"type": "text", "text": "fix [Selected diff]"},
		{"type": "text", "text": "\n\n---\nUser selections:\n" + strings.Repeat("y", 400)},
	}
	if _, spilled, err := SpillUserInputs("thr-2", shortWithSel); err != nil || spilled {
		t.Fatalf("short message with large selection should stay inline: spilled=%v err=%v", spilled, err)
	}

	// Question reply > 256 bytes stays inline.
	qReply := `<question_answers>[{"id":"q1","other":"` + strings.Repeat("z", 300) + `"}]</question_answers>`
	if _, spilled, err := SpillUserInputs("thr-2", []map[string]any{{"type": "text", "text": qReply}}); err != nil || spilled {
		t.Fatalf("question reply should stay inline: spilled=%v err=%v", spilled, err)
	}
}

func TestSpillUserInputsPathQuotingAndSecurity(t *testing.T) {
	// Spaces in TMPDIR are quoted cleanly and round-trip via ParseReference.
	spaceDir := filepath.Join(t.TempDir(), "tmp with spaces")
	if err := os.Mkdir(spaceDir, 0o700); err != nil {
		t.Fatal(err)
	}
	t.Setenv("TMPDIR", spaceDir)
	got, spilled, err := SpillUserInputs("thr-space", []map[string]any{{"type": "text", "text": strings.Repeat("s", 300)}})
	if err != nil || !spilled {
		t.Fatalf("expected spill with spaced TMPDIR: spilled=%v err=%v", spilled, err)
	}
	text, _ := got[0]["text"].(string)
	if !strings.HasPrefix(text, "@'") || !strings.HasSuffix(text, "'") {
		t.Fatalf("expected single-quoted path reference, got %q", text)
	}
	if ref, err := ParseReference(text); err != nil || !strings.HasPrefix(ref.Path, spaceDir) {
		t.Fatalf("ParseReference(%q) = %+v, err=%v", text, ref, err)
	}

	// Single quote in path falls back to double-quoted reference.
	quoted := FormatPathReference("/tmp/a'b/msg-1")
	if ref, err := ParseReference(quoted); err != nil || ref.Path != "/tmp/a'b/msg-1" {
		t.Fatalf("FormatPathReference double-quote roundtrip failed: %q -> %+v, err=%v", quoted, ref, err)
	}

	// Invalid session IDs are ignored safely.
	for _, bad := range []string{"", ".", "..", "../escape", "a/b"} {
		if _, spilled, err := SpillUserInputs(bad, []map[string]any{{"type": "text", "text": strings.Repeat("x", 300)}}); err != nil || spilled {
			t.Fatalf("bad sessionID %q should not spill: spilled=%v err=%v", bad, spilled, err)
		}
	}

	// Symlinked $SESSION_TMP is rejected.
	symRoot := t.TempDir()
	t.Setenv("TMPDIR", symRoot)
	target := t.TempDir()
	if err := os.Symlink(target, filepath.Join(symRoot, "mekugi-session-thr-sym")); err != nil {
		t.Fatal(err)
	}
	if _, spilled, err := SpillUserInputs("thr-sym", []map[string]any{{"type": "text", "text": strings.Repeat("x", 300)}}); err == nil || spilled {
		t.Fatalf("expected symlink rejection, got spilled=%v err=%v", spilled, err)
	}
}
