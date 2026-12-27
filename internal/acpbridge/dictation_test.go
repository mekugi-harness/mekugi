package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	"slices"
	"testing"

	"github.com/coder/websocket"
)

func TestGeminiDictation(t *testing.T) {
	b, err := New(Config{Agents: []AgentConfig{helperAgentConfig(t, "gemini", "gemini")}})
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	target := map[string]jsontext.Value{"sessionId": jsontext.Value(`"owned"`)}
	if err := b.ServeGeminiDictation(t.Context(), "unknown", target, nil); err == nil {
		t.Fatal("accepted unknown agent")
	}
	for _, invalid := range []map[string]jsontext.Value{
		{"sessionId": jsontext.Value(`""`)},
		{"accountId": jsontext.Value(`"one"`), "sessionId": jsontext.Value(`"two"`)},
		{"profile": jsontext.Value(`"other"`)},
	} {
		if err := b.ServeGeminiDictation(t.Context(), "gemini", invalid, nil); err == nil {
			t.Fatalf("accepted %v", invalid)
		}
	}
	client := connectBridgeWS(t, b)
	if resp := client.call("dictation/open", map[string]string{"agentId": "gemini"}); resp.Error == nil {
		t.Fatal("private speech method exposed on ACP proxy")
	}
	drafts := testDictation(t, []byte{0, 1}, false, func(ctx context.Context, conn *websocket.Conn) error {
		return b.ServeGeminiDictation(ctx, "gemini", target, conn)
	})
	if !slices.Equal(drafts, []string{"hi", "Hi."}) {
		t.Fatalf("unexpected drafts %v", drafts)
	}
}
