package launch

import (
	json "encoding/json/v2"
	"path/filepath"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestParseAutoCompactTokens(t *testing.T) {
	t.Parallel()

	ptr := func(v int64) *int64 { return &v }
	valid := []struct {
		input string
		want  *int64
	}{
		{"200000", ptr(200_000)},
		{"200_000", ptr(200_000)},
		{"200,000", ptr(200_000)},
		{"200k", ptr(200_000)},
		{"272K", ptr(272_000)},
		{"1.5k", ptr(1_500)},
		{"1m", ptr(1_000_000)},
		{"1M", ptr(1_000_000)},
		{"0.5m", ptr(500_000)},
		{"default", nil},
		{"RESET", nil},
		{" 500k ", ptr(500_000)},
	}
	for _, tc := range valid {
		got, err := parseAutoCompactTokens(tc.input)
		if err != nil {
			t.Fatalf("parseAutoCompactTokens(%q) unexpected error: %v", tc.input, err)
		}
		if (got == nil) != (tc.want == nil) || (got != nil && *got != *tc.want) {
			t.Fatalf("parseAutoCompactTokens(%q) = %v, want %v", tc.input, got, tc.want)
		}
	}

	invalid := []string{"", "   ", "0", "-100", "abc", "1.5", "1.2345k", "1g", "1.2.3k", "99999999999999999m"}
	for _, input := range invalid {
		if got, err := parseAutoCompactTokens(input); err == nil {
			t.Fatalf("parseAutoCompactTokens(%q) = %v, want error", input, got)
		}
	}
}

func TestDirectNativeAutoCompactSlashCommand(t *testing.T) {
	t.Parallel()

	socket := filepath.Join(shortTempDir(t), "app.sock")
	server := startMockNativeAppServer(t, socket)
	ctx := t.Context()
	conn, err := openDirectNativeConnection(ctx, socket, t.TempDir(), nil, nil, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	t.Cleanup(func() { _ = conn.Close() })

	ev := awaitDirectEvent(t, conn, func(ev sessionapi.NativeEvent) bool {
		return ev.Target().Thread != ""
	})

	sendCmd := func(text string) error {
		_, err := conn.Send(ctx, ev.Target(), sessionapi.NativeOperation{
			Composer: &sessionapi.NativeComposerInput{
				Intent: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer},
				Draft:  composer.Draft{Text: text},
			},
		})
		return err
	}

	if err := sendCmd("/autocompact 500k"); err != nil {
		t.Fatalf("/autocompact 500k failed: %v", err)
	}
	if err := sendCmd("/autocompact default"); err != nil {
		t.Fatalf("/autocompact default failed: %v", err)
	}
	if err := sendCmd("/autocompact 0"); err == nil {
		t.Fatalf("/autocompact 0 unexpectedly succeeded")
	}

	server.mu.Lock()
	count := len(server.params["thread/settings/update"])
	var rawParams, rawReset []byte
	if count >= 2 {
		rawParams = append([]byte(nil), server.params["thread/settings/update"][0]...)
		rawReset = append([]byte(nil), server.params["thread/settings/update"][1]...)
	}
	server.mu.Unlock()

	if count != 2 {
		t.Fatalf("thread/settings/update calls = %d, want 2", count)
	}

	var first map[string]any
	if err := json.Unmarshal(rawParams, &first); err != nil {
		t.Fatalf("unmarshal first update: %v", err)
	}
	if got := first["modelContextWindow"]; got != float64(500_000) {
		t.Fatalf("first modelContextWindow = %#v, want 500000", got)
	}

	var second map[string]any
	if err := json.Unmarshal(rawReset, &second); err != nil {
		t.Fatalf("unmarshal second update: %v", err)
	}
	if val, ok := second["modelContextWindow"]; !ok || val != nil {
		t.Fatalf("second modelContextWindow = (%#v, %v), want (nil, true)", val, ok)
	}

	choices := slashCommandsForState("thr-1", "", nil, false)
	found := false
	for _, choice := range choices {
		if choice.Name == "/autocompact" {
			found = true
			break
		}
	}
	if !found {
		t.Fatalf("/autocompact missing from slashCommandsForState")
	}
}
