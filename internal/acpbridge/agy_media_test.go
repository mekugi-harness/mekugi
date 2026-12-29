package acpbridge

import (
	"encoding/base64"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"testing"
)

func TestReadAndMergeAgyUserMedia(t *testing.T) {
	tmp := t.TempDir()
	sessionRoot := filepath.Join(tmp, "brain", "sess-1")
	uploadedDir := filepath.Join(sessionRoot, ".user_uploaded")
	logsDir := filepath.Join(sessionRoot, ".system_generated", "logs")
	if err := os.MkdirAll(uploadedDir, 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.MkdirAll(logsDir, 0o755); err != nil {
		t.Fatal(err)
	}

	// Minimal valid JPEG header bytes.
	imgBytes := []byte{0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, 'J', 'F', 'I', 'F'}
	imgPath := filepath.Join(uploadedDir, "shot.jpg")
	if err := os.WriteFile(imgPath, imgBytes, 0o600); err != nil {
		t.Fatal(err)
	}
	outsidePath := filepath.Join(tmp, "secret.jpg")
	if err := os.WriteFile(outsidePath, imgBytes, 0o600); err != nil {
		t.Fatal(err)
	}

	transcriptPath := filepath.Join(logsDir, "transcript.jsonl")
	row, err := json.Marshal(map[string]any{
		"step_index": 47,
		"type":       "USER_INPUT",
		"content":    "<USER_REQUEST>\nInteresting.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>",
		"media": []map[string]string{
			{"mime_type": "image/jpeg", "uri": imgPath},
			{"mime_type": "image/jpeg", "uri": outsidePath},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(transcriptPath, append(row, '\n'), 0o600); err != nil {
		t.Fatal(err)
	}

	entries := readAgyUserMediaFromFile(transcriptPath, sessionRoot)
	if len(entries) != 1 {
		t.Fatalf("expected 1 entry, got %d", len(entries))
	}
	if len(entries[0].Images) != 1 {
		t.Fatalf("expected 1 image (outside path rejected), got %d", len(entries[0].Images))
	}

	staging := &sessionTranscript{
		items: []sessionItem{
			{Kind: "user", ID: "u-0", Text: "First turn"},
			{Kind: "assistant", ID: "a-1", Text: "Reply"},
			{Kind: "user", ID: "u-2", Text: "Interesting."},
		},
	}
	mergeAgyUserMediaIntoTranscript(staging, entries)
	if len(staging.items[0].Images) != 0 {
		t.Fatalf("unexpected images on first turn: %d", len(staging.items[0].Images))
	}
	if len(staging.items[2].Images) != 1 {
		t.Fatalf("expected recovered image on second user turn, got %d", len(staging.items[2].Images))
	}
	var decoded struct {
		MimeType string `json:"mimeType"`
		Data     string `json:"data"`
	}
	if err := json.Unmarshal(staging.items[2].Images[0], &decoded); err != nil {
		t.Fatal(err)
	}
	if decoded.MimeType != "image/jpeg" {
		t.Fatalf("expected image/jpeg, got %q", decoded.MimeType)
	}
	if decoded.Data != base64.StdEncoding.EncodeToString(imgBytes) {
		t.Fatalf("unexpected base64 payload")
	}
}

