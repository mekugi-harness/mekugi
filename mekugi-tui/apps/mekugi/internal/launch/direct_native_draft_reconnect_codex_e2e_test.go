//go:build codex_e2e

package launch

import (
	"bytes"
	"context"
	json "encoding/json/v2"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"syscall"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

func TestNativeDaemonRecreatesConfirmedDraftSettings(t *testing.T) {
	home, workspace := t.TempDir(), t.TempDir()
	t.Setenv("CODEX_HOME", home)
	denied := filepath.Join(workspace, "private")
	if err := os.Mkdir(denied, 0700); err != nil {
		t.Fatal(err)
	}
	provider := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		reply := fixtureTextResponse("draft", "ok")
		defer reply.Body.Close()
		w.Header().Set("Content-Type", "text/event-stream")
		_, _ = io.Copy(w, reply.Body)
	}))
	defer provider.Close()
	config := fmt.Sprintf(`model_provider = "fixture"
model = "fixture"
default_permissions = "restricted"
[features]
fast_mode = true
[permissions.restricted.filesystem]
":root" = "read"
%q = "deny"
[model_providers.fixture]
name = "fixture"
base_url = %q
wire_api = "responses"
request_max_retries = 0
stream_max_retries = 0
`, denied, provider.URL+"/v1")
	if err := os.WriteFile(filepath.Join(home, "config.toml"), []byte(config), 0600); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 30*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	if _, err := ensureNativeServer(ctx, socket); err != nil {
		t.Fatal(err)
	}
	defer RunServer(context.Background(), []string{"stop", "--force", "--timeout", "3s", "--socket", socket}, io.Discard, io.Discard)
	conn, err := openDirectNativeConnection(ctx, socket, workspace, nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer func() { conn.Close() }()
	for _, tier := range []string{"", "default"} {
		if tier == "" {
			if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{Command: new("/permissions :workspace")}); err != nil {
				t.Fatal(err)
			}
		} else {
			if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{Command: new("/tier default")}); err != nil {
				t.Fatal(err)
			}
		}
		awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
			conn.mu.Lock()
			defer conn.mu.Unlock()
			return conn.permissionProfile == ":workspace" && ev.Frame.View.Caption.Tier == tier
		})
		status, _, err := queryDaemonStatus(ctx, socket)
		if err != nil || status == nil {
			t.Fatalf("managed daemon status: %v %v", status, err)
		}
		if err := syscall.Kill(status.PID, syscall.SIGKILL); err != nil {
			t.Fatal(err)
		}
		for {
			if _, err := conn.Next(); err != nil {
				break
			}
		}
		next, err := conn.Reconnect(ctx)
		if err != nil {
			t.Fatal(err)
		}
		conn.Close()
		conn = next.(*directNativeConnection)
		frame, err := conn.Next()
		if err != nil || frame.Frame.View.Caption.Tier != tier || conn.replacedDraftThread() == "" {
			t.Fatalf("replacement tier %q, want %q: %v", frame.Frame.View.Caption.Tier, tier, err)
		}
	}
	// The first turn records the native, effective policy, including any
	// deny entries inherited while changing profiles before either crash.
	var read struct {
		Thread struct {
			Path string `json:"path"`
		} `json:"thread"`
	}
	if err := conn.wire.Call(ctx, "thread/read", map[string]string{"threadId": conn.mainThread}, &read); err != nil {
		t.Fatal(err)
	}
	if err := conn.wire.Call(ctx, "turn/start", map[string]any{"threadId": conn.mainThread, "input": []map[string]string{{"type": "text", "text": "test"}}}, nil); err != nil {
		t.Fatal(err)
	}
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.Facts.Busy })
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return !ev.Frame.Facts.Busy })
	data, err := os.ReadFile(read.Thread.Path)
	if err != nil {
		t.Fatal(err)
	}
	for line := range bytes.Lines(data) {
		var row struct {
			Type    string `json:"type"`
			Payload struct {
				Profile struct {
					FileSystem struct {
						Entries []struct {
							Access string `json:"access"`
							Path   struct {
								Path string `json:"path"`
							} `json:"path"`
						} `json:"entries"`
					} `json:"file_system"`
				} `json:"permission_profile"`
			} `json:"payload"`
		}
		if json.Unmarshal(line, &row) == nil && row.Type == "turn_context" {
			for _, entry := range row.Payload.Profile.FileSystem.Entries {
				if entry.Access == "deny" && entry.Path.Path == denied {
					return
				}
			}
		}
	}
	t.Fatal("first turn did not retain the original profile's read denial")
}
