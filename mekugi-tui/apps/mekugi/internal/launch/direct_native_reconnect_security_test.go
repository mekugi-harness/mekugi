package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"maps"
	"path/filepath"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

func TestNativeReconnectPreservesInvocationGuardAndHookTrust(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	peer := startMockNativeAppServer(t, socket)
	args := []string{"--enable", "shell_guard", "--config", "bypass_hook_trust=false", "--low", "--yolo"}
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, args, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Main.ID != "" })
	peer.mu.Lock()
	old := peer.conn
	peer.mu.Unlock()
	_ = old.CloseNow()

	replacement := startMockNativeAppServer(t, socket)
	replacement.overrides["thread/resume"] = func(p jsontext.Value) any {
		var request struct {
			ThreadID string          `json:"threadId"`
			Config   map[string]bool `json:"config"`
		}
		want := map[string]bool{"features.shell_guard": true, "bypass_hook_trust": false}
		if err := json.Unmarshal(p, &request, json.RejectUnknownMembers(true)); err != nil || !maps.Equal(request.Config, want) {
			return mockRPCError("unexpected recovery parameters: " + string(p))
		}
		return map[string]any{"thread": map[string]string{"id": request.ThreadID}}
	}
	next, err := conn.Reconnect(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer next.Close()
}
