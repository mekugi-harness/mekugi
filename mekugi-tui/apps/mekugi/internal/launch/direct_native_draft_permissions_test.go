package launch

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"path/filepath"
	"slices"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

func TestNativeReconnectReplaysDraftPermissionScopes(t *testing.T) {
	for _, scenario := range []string{"restored", "initial profile changed", "profile rejected"} {
		t.Run(scenario, func(t *testing.T) {
			socket := filepath.Join(shortTempDir(t), "native.sock")
			peer := startMockNativeAppServer(t, socket)
			start := func(id, profile string) any {
				return map[string]any{"thread": map[string]string{"id": id}, "activePermissionProfile": map[string]string{"id": profile}}
			}
			peer.overrides["thread/start"] = func(jsontext.Value) any { return start("lost", "initial") }
			conn, err := openDirectNativeConnection(t.Context(), socket, "/ws", nil, nil, "", "")
			if err != nil {
				t.Fatal(err)
			}
			defer conn.Close()
			cmd := "/permissions acknowledged"
			if _, err := conn.Send(t.Context(), sessionapi.NativeTarget{}, sessionapi.NativeOperation{Command: &cmd}); err != nil {
				t.Fatal(err)
			}
			for _, profile := range []string{"deny-a", "deny-b", "deny-a", ":workspace"} {
				peer.send(t, map[string]any{
					"method": "thread/settings/updated", "params": map[string]any{"threadId": "lost", "threadSettings": map[string]any{
						"model": profile, "activePermissionProfile": map[string]string{"id": profile},
					}},
				})
				awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool { return ev.Frame.View.Caption.Model == profile })
			}
			peer.mu.Lock()
			old := peer.conn
			peer.mu.Unlock()
			_ = old.CloseNow()

			replacement := startMockNativeAppServer(t, socket)
			replacement.overrides["thread/resume"] = func(jsontext.Value) any {
				return mockRPCError("no rollout found for thread id lost")
			}
			replacement.overrides["thread/start"] = func(jsontext.Value) any {
				if scenario == "initial profile changed" {
					return start("fresh", "different")
				}
				return start("fresh", "initial")
			}
			var restored []string
			replacement.overrides["thread/settings/update"] = func(p jsontext.Value) any {
				var request struct {
					ThreadID string `json:"threadId"`
					Profile  string `json:"permissions"`
				}
				if err := json.Unmarshal(p, &request, json.RejectUnknownMembers(true)); err != nil || request.ThreadID != "fresh" {
					return mockRPCError("unexpected settings update: " + string(p))
				}
				restored = append(restored, request.Profile)
				if scenario == "profile rejected" {
					return mockRPCError("profile unavailable")
				}
				return map[string]any{}
			}
			next, err := conn.Reconnect(t.Context())
			if next != nil {
				defer next.Close()
			}
			var want []string
			switch scenario {
			case "restored":
				want = []string{"acknowledged", "deny-b", "deny-a", ":workspace"}
				if err != nil {
					t.Fatal(err)
				}
			case "profile rejected":
				want = []string{"acknowledged"}
			}
			if !slices.Equal(restored, want) || (scenario != "restored" && err == nil) {
				t.Fatalf("restored %v, want %v; err = %v", restored, want, err)
			}
		})
	}
}
