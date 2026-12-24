package acpbridge

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestReadAgyTranscriptUsageFromFile(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "transcript.jsonl")

	// Include a huge trailing tool result (>64 KiB) after the latest PLANNER_RESPONSE
	// to verify multi-chunk backwards scanning.
	bigContent := strings.Repeat("x", 90<<10)
	lines := strings.Join([]string{
		`{"step_index":1,"type":"PLANNER_RESPONSE","input_tokens":1000,"cache_read_tokens":5000,"output_tokens":200}`,
		`{"step_index":2,"type":"PLANNER_RESPONSE","input_tokens":5479,"cache_read_tokens":226672,"output_tokens":1122}`,
		`{"step_index":3,"type":"GENERIC","content":"` + bigContent + `"}`,
	}, "\n") + "\n"
	if err := os.WriteFile(path, []byte(lines), 0o600); err != nil {
		t.Fatal(err)
	}

	used, model, ok := readAgyTranscriptUsageFromFile(path)
	if !ok {
		t.Fatal("expected usage to be found")
	}
	want := int64(5479 + 226672 + 1122)
	if used != want {
		t.Fatalf("used=%d, want %d", used, want)
	}
	_ = model
}

func TestReadAgyTranscriptUsageFirstLineOnly(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "transcript.jsonl")
	if err := os.WriteFile(path, []byte(`{"step_index":0,"type":"PLANNER_RESPONSE","input_tokens":12000,"cache_read_tokens":0,"output_tokens":345}`), 0o600); err != nil {
		t.Fatal(err)
	}
	used, _, ok := readAgyTranscriptUsageFromFile(path)
	if !ok || used != 12345 {
		t.Fatalf("got (%d, %v), want (12345, true)", used, ok)
	}
}

func TestResolveAgyTranscriptPathRejectsTraversal(t *testing.T) {
	if _, ok := resolveAgyTranscriptPath(AgentConfig{}, "../escape"); ok {
		t.Fatal("expected traversal session ID to be rejected")
	}
	if _, ok := resolveAgyTranscriptPath(AgentConfig{}, "a/b"); ok {
		t.Fatal("expected slash session ID to be rejected")
	}
	p, ok := resolveAgyTranscriptPath(AgentConfig{Args: []string{"acp", "--gemini-dir", "/tmp/g", "--app_data_dir=custom-cli"}}, "abc-123")
	if !ok {
		t.Fatal("expected valid path")
	}
	want := filepath.Join("/tmp/g", "custom-cli", "brain", "abc-123", ".system_generated", "logs", "transcript.jsonl")
	if p != want {
		t.Fatalf("path=%q, want %q", p, want)
	}
}
