package launch

import (
	"context"
	"encoding/json/jsontext"
	"encoding/json/v2"
	"path/filepath"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
)

func TestPersistentModelFilteringAndFallbackEffort(t *testing.T) {
	models := []directWireModel{
		{
			ID:                     "gpt-6.3-astra",
			Model:                  "gpt-6.3-astra",
			DisplayName:            "GPT-6.3-Astra",
			DefaultReasoningEffort: "low",
			SupportedReasoningEfforts: []struct {
				ReasoningEffort string `json:"reasoningEffort"`
				Description     string `json:"description"`
			}{
				{ReasoningEffort: "low"},
				{ReasoningEffort: "high"},
				{ReasoningEffort: "persistent"},
			},
		},
		{
			ID:          "gpt-reserve",
			Model:       "gpt-reserve",
			DisplayName: "Luna Reserve",
			SupportedReasoningEfforts: []struct {
				ReasoningEffort string `json:"reasoningEffort"`
				Description     string `json:"description"`
			}{
				{ReasoningEffort: "persistent"},
			},
		},
		{
			ID:          "hidden-persistent",
			Model:       "hidden-persistent",
			DisplayName: "Hidden Persistent",
			Hidden:      true,
			SupportedReasoningEfforts: []struct {
				ReasoningEffort string `json:"reasoningEffort"`
				Description     string `json:"description"`
			}{
				{ReasoningEffort: "persistent"},
			},
		},
		{
			ID:                     "gpt-6.2-sol",
			Model:                  "gpt-6.2-sol",
			DisplayName:            "GPT-6.2 Sol",
			DefaultReasoningEffort: "medium",
			SupportedReasoningEfforts: []struct {
				ReasoningEffort string `json:"reasoningEffort"`
				Description     string `json:"description"`
			}{
				{ReasoningEffort: "medium"},
				{ReasoningEffort: "high"},
			},
		},
	}

	eligible := persistentWireModels(models)
	if len(eligible) != 1 || eligible[0].Model != "gpt-6.3-astra" {
		t.Fatalf("expected only gpt-6.3-astra as eligible, got %+v", eligible)
	}

	astra := eligible[0]
	if got := nonPersistentFallbackEffort(astra, "high"); got != "high" {
		t.Fatalf("expected previous supported effort high, got %q", got)
	}
	if got := nonPersistentFallbackEffort(astra, "xhigh"); got != "low" {
		t.Fatalf("expected fallback to default effort low, got %q", got)
	}
	if got := nonPersistentFallbackEffort(directWireModel{
		DefaultReasoningEffort: "persistent",
		SupportedReasoningEfforts: []struct {
			ReasoningEffort string `json:"reasoningEffort"`
			Description     string `json:"description"`
		}{
			{ReasoningEffort: "persistent"},
			{ReasoningEffort: "medium"},
		},
	}, ""); got != "medium" {
		t.Fatalf("expected first non-persistent effort medium, got %q", got)
	}
	if got := nonPersistentFallbackEffort(directWireModel{
		DefaultReasoningEffort: "persistent",
		SupportedReasoningEfforts: []struct {
			ReasoningEffort string `json:"reasoningEffort"`
			Description     string `json:"description"`
		}{
			{ReasoningEffort: "persistent"},
		},
	}, "high"); got != "" {
		t.Fatalf("expected empty fallback when only persistent exists, got %q", got)
	}
}

func TestPersistentSlashMenuVisibilityAndDescription(t *testing.T) {
	ineligible := []directWireModel{{ID: "gpt-5", Model: "gpt-5"}}
	eligible := []directWireModel{{
		ID:    "gpt-6.3-astra",
		Model: "gpt-6.3-astra",
		SupportedReasoningEfforts: []struct {
			ReasoningEffort string `json:"reasoningEffort"`
			Description     string `json:"description"`
		}{
			{ReasoningEffort: "low"},
			{ReasoningEffort: "persistent"},
		},
	}}

	findPersistent := func(choices []completion.Choice) (completion.Choice, bool) {
		for _, c := range choices {
			if c.Name == "/persistent" {
				return c, true
			}
		}
		return completion.Choice{}, false
	}

	if c, ok := findPersistent(slashCommandsForState("thr-main", "high", eligible, true)); !ok || c.Description != "Enable persistent mode" {
		t.Fatalf("expected Enable persistent mode, got ok=%v choice=%+v", ok, c)
	}
	if c, ok := findPersistent(slashCommandsForState("thr-main", "persistent", ineligible, true)); !ok || c.Description != "Disable persistent mode" {
		t.Fatalf("expected Disable persistent mode while active, got ok=%v choice=%+v", ok, c)
	}
	if _, ok := findPersistent(slashCommandsForState("thr-main", "high", ineligible, true)); ok {
		t.Fatal("expected /persistent to be hidden when catalog has no eligible models")
	}
}

func TestDirectNativePersistentToggleAndModelPicker(t *testing.T) {
	socket := filepath.Join(shortTempDir(t), "native.sock")
	srv := startMockNativeAppServer(t, socket)
	srv.mu.Lock()
	srv.overrides["model/list"] = func(jsontext.Value) any {
		return map[string]any{
			"data": []map[string]any{
				{
					"id":                     "gpt-6.2-sol",
					"model":                  "gpt-6.2-sol",
					"displayName":            "GPT-6.2 Sol",
					"description":            "Fast coding model",
					"defaultReasoningEffort": "medium",
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "medium", "description": "Balanced"},
						{"reasoningEffort": "high", "description": "Deep"},
					},
				},
				{
					"id":                     "gpt-6.3-astra",
					"model":                  "gpt-6.3-astra",
					"displayName":            "GPT-6.3-Astra",
					"description":            "Our most capable model",
					"defaultReasoningEffort": "low",
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "low", "description": "Fast"},
						{"reasoningEffort": "high", "description": "Deep"},
						{"reasoningEffort": "persistent", "description": "Keep working"},
					},
				},
				{
					"id":          "gpt-reserve",
					"model":       "gpt-reserve",
					"displayName": "Luna Reserve",
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "persistent", "description": "Keep working"},
					},
				},
				{
					"id":          "hidden-astra",
					"model":       "hidden-astra",
					"displayName": "Hidden Astra",
					"hidden":      true,
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "persistent", "description": "Keep working"},
					},
				},
			},
		}
	}
	srv.mu.Unlock()

	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()

	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	defer conn.Close()
	<-srv.ready

	drain := func() sessionapi.NativeEvent {
		var last sessionapi.NativeEvent
		for {
			select {
			case ev := <-conn.events:
				last = ev
			default:
				return last
			}
		}
	}
	drain()

	// Reject extra arguments.
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Command: new("/persistent on"),
	}); err == nil || !strings.Contains(err.Error(), "Usage: /persistent") {
		t.Fatalf("expected usage error for /persistent on, got %v", err)
	}

	// Start on an ineligible model with medium effort: /persistent opens an eligible-only picker.
	conn.handleNotification(appserver.Message{
		Method: "thread/settings/updated",
		Params: jsontext.Value(`{"threadId":"thr-main","threadSettings":{"model":"gpt-6.2-sol","effort":"medium"}}`),
	})
	drain()

	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Command: new("/persistent"),
	}); err != nil {
		t.Fatalf("/persistent picker: %v", err)
	}
	ev := drain()
	if ev.Frame.View.Menu == nil || ev.Frame.View.Menu.Kind != sessionpresentation.MenuSettings ||
		ev.Frame.View.Menu.Setting != "/persistent" ||
		ev.Frame.View.Menu.Title != "Select a model for persistent mode" ||
		len(ev.Frame.View.Menu.Choices) != 1 || ev.Frame.View.Menu.Choices[0].Name != "gpt-6.3-astra" {
		t.Fatalf("unexpected /persistent picker menu: %+v", ev.Frame.View.Menu)
	}

	// Selecting an eligible model applies both model and effort=persistent.
	menuID := ev.Frame.View.Menu.ID
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Menu: &sessionpresentation.MenuAction{
			Thread: "thr-main",
			Menu:   menuID,
			Kind:   sessionpresentation.MenuAccept,
			Choice: completion.ChoiceID{Name: "gpt-6.3-astra"},
		},
	}); err != nil {
		t.Fatalf("accept /persistent picker: %v", err)
	}

	srv.mu.Lock()
	updates := slices.Clone(srv.params["thread/settings/update"])
	srv.mu.Unlock()
	var firstUpdate map[string]any
	if len(updates) != 1 || json.Unmarshal(updates[0], &firstUpdate) != nil ||
		firstUpdate["threadId"] != "thr-main" || firstUpdate["model"] != "gpt-6.3-astra" || firstUpdate["effort"] != "persistent" {
		t.Fatalf("expected atomic model+persistent update, got %s", updates)
	}

	// Server confirms gpt-6.3-astra + persistent. Slash completion now advertises Disable persistent mode.
	conn.handleNotification(appserver.Message{
		Method: "thread/settings/updated",
		Params: jsontext.Value(`{"threadId":"thr-main","threadSettings":{"model":"gpt-6.3-astra","effort":"persistent"}}`),
	})
	drain()
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Completion: &sessionapi.NativeEditorInput{
			Target: conversation.EditorTarget{Revision: 1},
			Draft:  composer.Draft{Text: "/per"},
		},
	}); err != nil {
		t.Fatalf("slash completion: %v", err)
	}
	ev = drain()
	if ev.Frame.View.Menu == nil || len(ev.Frame.View.Menu.Choices) == 0 ||
		ev.Frame.View.Menu.Choices[0].Name != "/persistent" ||
		ev.Frame.View.Menu.Choices[0].Description != "Disable persistent mode" {
		t.Fatalf("expected Disable persistent mode completion, got %+v", ev.Frame.View.Menu)
	}

	// Running /persistence (alias) disables persistent mode. Previous effort "medium" isn't supported by astra -> falls back to default "low".
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Command: new("/persistence"),
	}); err != nil {
		t.Fatalf("/persistence disable: %v", err)
	}
	srv.mu.Lock()
	updates = slices.Clone(srv.params["thread/settings/update"])
	srv.mu.Unlock()
	var secondUpdate map[string]any
	if len(updates) != 2 || json.Unmarshal(updates[1], &secondUpdate) != nil ||
		secondUpdate["effort"] != "low" {
		t.Fatalf("expected fallback effort low, got %s", updates)
	}

	// On eligible gpt-6.3-astra with effort "high", /persistent enables immediately and toggling off restores "high".
	conn.handleNotification(appserver.Message{
		Method: "thread/settings/updated",
		Params: jsontext.Value(`{"threadId":"thr-main","threadSettings":{"model":"gpt-6.3-astra","effort":"high"}}`),
	})
	drain()
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Command: new("/persistent"),
	}); err != nil {
		t.Fatalf("/persistent enable on eligible model: %v", err)
	}
	conn.handleNotification(appserver.Message{
		Method: "thread/settings/updated",
		Params: jsontext.Value(`{"threadId":"thr-main","threadSettings":{"model":"gpt-6.3-astra","effort":"persistent"}}`),
	})
	drain()
	if _, err := conn.Send(ctx, sessionapi.NativeTarget{}, sessionapi.NativeOperation{
		Command: new("/persistent"),
	}); err != nil {
		t.Fatalf("/persistent disable restore high: %v", err)
	}
	srv.mu.Lock()
	updates = slices.Clone(srv.params["thread/settings/update"])
	srv.mu.Unlock()
	var thirdUpdate, fourthUpdate map[string]any
	if len(updates) != 4 || json.Unmarshal(updates[2], &thirdUpdate) != nil || json.Unmarshal(updates[3], &fourthUpdate) != nil ||
		thirdUpdate["effort"] != "persistent" || fourthUpdate["effort"] != "high" {
		t.Fatalf("expected enable persistent then restore high, got %s", updates)
	}
}

func TestPersistentSlashCompletionUsesPerThreadCatalog(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	srv := startMockNativeAppServer(t, socket)
	srv.mu.Lock()
	srv.overrides["model/list"] = func(raw jsontext.Value) any {
		var params map[string]any
		_ = json.Unmarshal(raw, &params)
		if params["threadId"] == "thr-eligible" {
			return map[string]any{
				"data": []map[string]any{
					{
						"id":                     "gpt-6.3-astra",
						"model":                  "gpt-6.3-astra",
						"displayName":            "GPT-6.3-Astra",
						"defaultReasoningEffort": "low",
						"supportedReasoningEfforts": []map[string]any{
							{"reasoningEffort": "low", "description": "Fast"},
							{"reasoningEffort": "persistent", "description": "Keep working"},
						},
					},
				},
			}
		}
		return map[string]any{
			"data": []map[string]any{
				{
					"id":                     "gpt-6.2-sol",
					"model":                  "gpt-6.2-sol",
					"displayName":            "GPT-6.2-Sol",
					"defaultReasoningEffort": "medium",
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "medium", "description": "Balanced"},
					},
				},
			},
		}
	}
	srv.overrides["thread/resume"] = func(jsontext.Value) any {
		return map[string]any{
			"thread":          map[string]any{"id": "thr-eligible", "cwd": "/tmp/ws"},
			"model":           "gpt-6.3-astra",
			"reasoningEffort": "low",
		}
	}
	srv.mu.Unlock()

	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	defer func() { _ = conn.Close() }()

	// Load ineligible catalog on initial thread.
	if _, err := conn.listWireModels(ctx, "thr-main"); err != nil {
		t.Fatalf("listWireModels(thr-main): %v", err)
	}
	conn.handleCompletion(ctx, sessionapi.NativeEditorInput{
		Draft: composer.Draft{Text: "/per"},
	})
	conn.mu.Lock()
	if conn.menu != nil && slices.ContainsFunc(conn.menu.View.Choices, func(c completion.Choice) bool { return c.Name == "/persistent" }) {
		t.Fatalf("expected /persistent hidden on ineligible thr-main, got %+v", conn.menu.View.Choices)
	}
	conn.mu.Unlock()

	// Resume an eligible thread; completion must not reuse thr-main's cached catalog.
	if err := conn.attachResumedThread(ctx, "thr-eligible", map[string]any{"threadId": "thr-eligible"}); err != nil {
		t.Fatalf("attachResumedThread: %v", err)
	}
	conn.handleCompletion(ctx, sessionapi.NativeEditorInput{
		Draft: composer.Draft{Text: "/per"},
	})
	conn.mu.Lock()
	defer conn.mu.Unlock()
	if conn.menu == nil || conn.menu.Kind != sessionpresentation.MenuCompletion || !slices.ContainsFunc(conn.menu.View.Choices, func(c completion.Choice) bool { return c.Name == "/persistent" }) {
		t.Fatalf("expected /persistent offered after resuming eligible thread, got %+v", conn.menu)
	}
}

func TestSideChatDoesNotInheritPersistentEffort(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	srv := startMockNativeAppServer(t, socket)
	srv.mu.Lock()
	srv.overrides["thread/fork"] = func(jsontext.Value) any {
		return map[string]any{
			"thread":          map[string]any{"id": "thr-side", "cwd": "/tmp/ws"},
			"model":           "gpt-6.3-astra",
			"reasoningEffort": "persistent",
		}
	}
	srv.overrides["model/list"] = func(jsontext.Value) any {
		return map[string]any{
			"data": []map[string]any{
				{
					"id":                     "gpt-6.3-astra",
					"model":                  "gpt-6.3-astra",
					"displayName":            "GPT-6.3-Astra",
					"defaultReasoningEffort": "persistent",
					"supportedReasoningEfforts": []map[string]any{
						{"reasoningEffort": "low", "description": "Fast"},
						{"reasoningEffort": "medium", "description": "Balanced"},
						{"reasoningEffort": "persistent", "description": "Keep working"},
					},
				},
			},
		}
	}
	srv.mu.Unlock()

	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatalf("openDirectNativeConnection: %v", err)
	}
	defer func() { _ = conn.Close() }()

	if err := conn.startSide(ctx, composer.Draft{Text: "check logs"}); err != nil {
		t.Fatalf("startSide: %v", err)
	}
	srv.mu.Lock()
	updates := slices.Clone(srv.params["thread/settings/update"])
	srv.mu.Unlock()
	var update map[string]any
	if len(updates) != 1 || json.Unmarshal(updates[0], &update) != nil ||
		update["threadId"] != "thr-side" || update["effort"] != "medium" {
		t.Fatalf("expected side thread effort reset to medium, got %s", updates)
	}
	conn.mu.Lock()
	sideEffort := conn.sideEffort
	conn.mu.Unlock()
	if sideEffort != "medium" {
		t.Fatalf("expected sideEffort=medium, got %q", sideEffort)
	}
}
