package acpbridge

import (
	"bytes"
	"context"
	"encoding/binary"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func testDictation(t *testing.T, pcm []byte, expectStart bool, serve func(context.Context, *websocket.Conn) error) []string {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 35*time.Second)
	defer cancel()
	result := make(chan error, 1)
	remote := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err == nil {
			defer conn.CloseNow()
			err = serve(ctx, conn)
		}
		result <- err
	}))
	defer remote.Close()
	conn, _, err := websocket.Dial(ctx, remote.URL, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	var drafts []string
	for {
		_, data, err := conn.Read(ctx)
		if err != nil {
			t.Fatal(err, <-result)
		}
		var e controlapi.DictationEvent
		if err := json.Unmarshal(data, &e); err != nil {
			t.Fatal(err)
		}
		if expectStart {
			if !e.AgyStarting || e.Ready {
				t.Fatalf("expected startup before ready, got %+v", e)
			}
			expectStart = false
			continue
		}
		if e.AgyStarting {
			t.Fatal("unexpected AGY startup")
		}
		if e.Ready {
			go func() {
				for len(pcm) > 0 {
					n := min(3200, len(pcm))
					frame, _ := json.Marshal(controlapi.DictationFrame{Audio: pcm[:n]})
					if conn.Write(ctx, websocket.MessageText, frame) != nil {
						return
					}
					pcm = pcm[n:]
				}
				_ = conn.Write(ctx, websocket.MessageText, []byte(`{"stop":true}`))
			}()
			continue
		}
		drafts = append(drafts, e.Text)
		if e.Done {
			if err := <-result; err != nil {
				t.Fatal(err)
			}
			return drafts
		}
	}
}

func dictationFixture(t *testing.T, start string) (*Bridge, string) {
	t.Helper()
	home := t.TempDir()
	t.Setenv("HOME", home)
	dir := filepath.Join(home, ".gemini", "antigravity-cli", "daemon")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	command := filepath.Join(home, "agy")
	script := `#!/bin/sh
set -eu
[ "$#" = 2 ] && [ "$1" = server ] && [ "$2" = start ] || exit 1
cd "$HOME/.gemini/antigravity-cli/daemon"
echo "$*" >> starts
umask 077
` + start
	if err := os.WriteFile(command, []byte(script), 0700); err != nil {
		t.Fatal(err)
	}
	cfg := AgentConfig{Kind: "agy", Command: command, Args: []string{"acp", "--stdio"}}
	return &Bridge{agents: map[string]*agentProcess{"agy": {cfg: cfg}}}, filepath.Join(dir, "cli-server.json")
}

func TestAgyDictation(t *testing.T) {
	chunk := make(chan struct{}, 1)
	end := make(chan struct{}, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Codeium-Csrf-Token") != "fixture" || r.Header.Get("Connect-Protocol-Version") != "1" {
			t.Error("missing daemon headers")
		}
		data, _ := io.ReadAll(r.Body)
		const prefix = "/exa.language_server_pb.LanguageServerService/"
		switch strings.TrimPrefix(r.URL.Path, prefix) {
		case "StreamAudioTranscription":
			if len(data) < 5 || int(binary.BigEndian.Uint32(data[1:5])) != len(data)-5 || !bytes.Contains(data, []byte("audio/pcm;rate=16000")) {
				t.Error("invalid setup")
			}
			emit := func(flags byte, message string) {
				_, _ = w.Write(binary.BigEndian.AppendUint32([]byte{flags}, uint32(len(message))))
				_, _ = io.WriteString(w, message)
				w.(http.Flusher).Flush()
			}
			emit(0, `{"ready":{"sessionId":"recording"}}`)
			select {
			case <-chunk:
			case <-r.Context().Done():
				return
			}
			emit(0, `{"transcription":{"text":"hello"}}`)
			select {
			case <-end:
			case <-r.Context().Done():
				return
			}
			emit(0, `{"transcription":{"text":"hello world","isFinal":true}}`)
			emit(0, `{"complete":{}}`)
			emit(2, `{}`)
		case "SendAudioChunk":
			var request struct {
				ID   string `json:"sessionId"`
				Data []byte `json:"data"`
				Seq  *int   `json:"sequenceNumber"`
			}
			if json.Unmarshal(data, &request) != nil || request.ID != "recording" || !bytes.Equal(request.Data, []byte{0, 1}) || request.Seq == nil || *request.Seq != 0 {
				t.Errorf("wrong chunk: %s", data)
			}
			chunk <- struct{}{}
			_, _ = io.WriteString(w, "{}")
		case "EndAudioSession":
			var request struct {
				ID   string `json:"sessionId"`
				Last *int   `json:"lastSequenceNumber"`
			}
			if json.Unmarshal(data, &request) != nil || request.ID != "recording" || request.Last == nil || *request.Last != 0 {
				t.Errorf("wrong end: %s", data)
			}
			end <- struct{}{}
			_, _ = io.WriteString(w, "{}")
		default:
			t.Error("wrong method", r.URL.Path)
		}
	}))
	defer server.Close()
	discovery := func(pid int) string {
		return fmt.Sprintf(`{"schemaVersion":1,"protocolVersion":1,"pid":%d,"port":%d,"csrfToken":"fixture"}`, pid, server.Listener.Addr().(*net.TCPAddr).Port)
	}
	for _, tc := range []struct {
		name   string
		pid    int
		starts int
	}{
		{"missing", 0, 1},
		{"running", os.Getpid(), 0},
		{"dead", 2147483647, 1},
	} {
		t.Run(tc.name, func(t *testing.T) {
			b, path := dictationFixture(t, "echo '"+discovery(os.Getpid())+"' > cli-server.json")
			if tc.pid != 0 {
				if err := os.WriteFile(path, []byte(discovery(tc.pid)), 0600); err != nil {
					t.Fatal(err)
				}
			}
			drafts := testDictation(t, []byte{0, 1}, tc.starts != 0, func(ctx context.Context, conn *websocket.Conn) error {
				return b.ServeDictation(ctx, "agy", conn)
			})
			if strings.Join(drafts, "|") != "hello|hello world|hello world" {
				t.Fatal(drafts)
			}
			starts, err := os.ReadFile(filepath.Join(filepath.Dir(path), "starts"))
			if err != nil && !errors.Is(err, os.ErrNotExist) {
				t.Fatal(err)
			}
			if string(starts) != strings.Repeat("server start\n", tc.starts) {
				t.Fatalf("starts = %q", starts)
			}
		})
	}
}

func TestAgyDictationStartupFailures(t *testing.T) {
	for _, tc := range []struct {
		name, start string
		want        error
	}{
		{"signed out", "echo private-output >&2; exit 1", errAgyStart},
		{"still missing", "exit 0", errAgyStart},
		{"invalid discovery", "echo '{}' > cli-server.json", errAgyServer},
	} {
		t.Run(tc.name, func(t *testing.T) {
			b, _ := dictationFixture(t, tc.start)
			if _, err := b.dictationServer(t.Context(), "agy", func() error { return nil }); !errors.Is(err, tc.want) {
				t.Fatalf("startup error = %v, want %v", err, tc.want)
			}
		})
	}
}

func TestAgyDictationAllowsDefaultOverlay(t *testing.T) {
	b, path := dictationFixture(t, "exit 1")
	t.Setenv("XDG_STATE_HOME", filepath.Join(os.Getenv("HOME"), ".local", "state"))

	def := AgyDefaultConfig(t.TempDir(), "http://127.0.0.1:43210/mcp", "tok-xyz")
	def.Command = b.agents["agy"].cfg.Command
	b.agents["agy"].cfg = def

	if err := os.WriteFile(path, []byte(fmt.Sprintf(`{"schemaVersion":1,"protocolVersion":1,"pid":%d,"port":12345,"csrfToken":"fixture"}`, os.Getpid())), 0o600); err != nil {
		t.Fatal(err)
	}
	server, err := b.dictationServer(t.Context(), "agy", func() error {
		t.Error("unexpected startup when default daemon is already running")
		return nil
	})
	if err != nil {
		t.Fatalf("overlay config rejected: %v", err)
	}
	if server.Port != 12345 || server.CSRF != "fixture" {
		t.Fatalf("unexpected daemon: %+v", server)
	}

	// Overlay also works when antigravity-cli has not been created yet.
	overlayDir := agyGeminiOverlayDir()
	if err := os.Remove(filepath.Join(overlayDir, "antigravity-cli")); err != nil {
		t.Fatal(err)
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	started := false
	if _, err := b.dictationServer(t.Context(), "agy", func() error {
		started = true
		return nil
	}); !errors.Is(err, errAgyStart) {
		t.Fatalf("missing antigravity-cli under overlay: err = %v, want %v", err, errAgyStart)
	}
	if !started {
		t.Fatal("expected daemon startup attempt for overlay without antigravity-cli yet")
	}
}

func TestAgyDictationRejectsBeforeStartup(t *testing.T) {
	b, path := dictationFixture(t, "exit 1")
	t.Setenv("XDG_STATE_HOME", filepath.Join(os.Getenv("HOME"), ".local", "state"))
	unexpectedStart := func() error {
		t.Error("announced startup for invalid account or discovery")
		return nil
	}
	cfg := &b.agents["agy"].cfg
	for _, args := range [][]string{
		{"acp", "--gemini-dir=custom"},
		{"acp", "--gemini-dir", "custom"},
		{"acp", "--app-data-dir=other"},
		{"acp", "--cli-dir-name=alt"},
		{"acp", "--cli_dir_name", "alt"},
	} {
		cfg.Args = args
		if _, err := b.dictationServer(t.Context(), "agy", unexpectedStart); err == nil {
			t.Fatalf("accepted custom account args %v", args)
		}
	}

	// A separate non-symlink antigravity-cli inside the overlay dir is rejected.
	overlayDir := agyGeminiOverlayDir()
	if err := os.MkdirAll(filepath.Join(overlayDir, "antigravity-cli"), 0o700); err != nil {
		t.Fatal(err)
	}
	cfg.Args = []string{"acp", "--gemini-dir", overlayDir}
	if _, err := b.dictationServer(t.Context(), "agy", unexpectedStart); err == nil {
		t.Fatal("accepted non-symlink antigravity-cli inside overlay dir")
	}

	cfg.Args = nil
	if err := os.Symlink("missing", path); err != nil {
		t.Fatal(err)
	}
	if _, err := b.dictationServer(t.Context(), "agy", unexpectedStart); !errors.Is(err, errAgyServer) {
		t.Fatalf("symlink error = %v", err)
	}
	if _, err := os.Stat(filepath.Join(filepath.Dir(path), "starts")); !errors.Is(err, os.ErrNotExist) {
		t.Fatalf("unexpected startup: %v", err)
	}
}

func TestAudioTerminalError(t *testing.T) {
	body := []byte(`{"error":{"code":"unavailable"}}`)
	data := append(binary.BigEndian.AppendUint32([]byte{2}, uint32(len(body))), body...)
	if _, _, err := nextAudioEvent(bytes.NewReader(data)); err == nil {
		t.Fatal("ignored Connect error")
	}
}
