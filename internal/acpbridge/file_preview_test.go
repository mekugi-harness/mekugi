package acpbridge

import (
	json "encoding/json/v2"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

func TestACPFilePreview(t *testing.T) {
	dir := t.TempDir()
	work := filepath.Join(dir, "project")
	if err := os.Mkdir(work, 0700); err != nil {
		t.Fatal(err)
	}
	for path, data := range map[string]string{"notes.txt": "hello", "binary": "a\x00b", "large": strings.Repeat("x", detailFileLimit+1), "../outside": "private"} {
		if err := os.WriteFile(filepath.Join(work, path), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	if err := os.Symlink(filepath.Join(dir, "outside"), filepath.Join(work, "escape")); err != nil {
		t.Fatal(err)
	}
	key := sessionKey{agentID: "generic", sessionID: "active"}
	b := &Bridge{agents: map[string]*agentProcess{"generic": {cfg: AgentConfig{Kind: "acp"}}}, sessions: map[sessionKey]*sessionState{key: {cwd: work}}}
	post := func(form url.Values, status int) string {
		t.Helper()
		form.Set("agentId", "generic")
		if !form.Has("sessionId") {
			form.Set("sessionId", "active")
		}
		r := httptest.NewRequest("POST", "/api/acp/file", strings.NewReader(form.Encode()))
		r.Header.Set("Content-Type", "application/x-www-form-urlencoded")
		rec := httptest.NewRecorder()
		b.ServeFile(rec, r)
		if rec.Code != status {
			t.Fatalf("%v: got %d, want %d", form, rec.Code, status)
		}
		return rec.Body.String()
	}
	absolute := filepath.Join(work, "notes.txt")
	body := post(url.Values{"paths": {"notes.txt", absolute, "missing", "escape", "../outside", "."}}, 200)
	var result struct {
		Paths []string `json:"paths"`
	}
	if json.Unmarshal([]byte(body), &result) != nil || !slices.Equal(result.Paths, []string{"notes.txt", absolute}) {
		t.Fatal(body)
	}
	for _, path := range []string{"notes.txt", absolute} {
		var file struct {
			Text string `json:"text"`
		}
		body = post(url.Values{"path": {path}}, 200)
		if json.Unmarshal([]byte(body), &file) != nil || file.Text != "hello" {
			t.Fatal(body)
		}
	}
	post(url.Values{"sessionId": {"other"}, "path": {"notes.txt"}}, 404)
	for _, path := range []string{"escape", "../outside", filepath.Join(dir, "outside"), ".", "missing"} {
		post(url.Values{"path": {path}}, 404)
	}
	for _, path := range []string{"binary", "large"} {
		post(url.Values{"path": {path}}, 422)
	}
	post(url.Values{"paths": slices.Repeat([]string{"notes.txt"}, 33)}, 400)
}
