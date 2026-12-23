package terminalsession

import (
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestStatusPanelContextRenderWideAndNarrow(t *testing.T) {
	var panel StatusPanel
	view := sessionpresentation.View{
		Panel: &sessionpresentation.PanelView{
			ID: 7,
			Context: &sessionpresentation.ContextBreakdownView{
				Model:              "gpt-5.4",
				ReasoningEffort:    "high",
				UsedTokens:         50_000,
				ContextWindow:      200_000,
				AutoCompactLimit:   180_000,
				UsageNoticePercent: 50,
				Categories: []sessionpresentation.ContextBreakdownCategory{
					{ID: "systemInstructions", Label: "System prompt & instructions", Tokens: 10_000},
					{ID: "skills", Label: "Loaded skills", Tokens: 5_000},
					{ID: "userMessages", Label: "User messages", Tokens: 35_000},
					{ID: "freeSpace", Label: "Free space", Tokens: 150_000},
				},
				Skills: []sessionpresentation.ContextBreakdownItem{
					{Name: "rust-review", Path: "/skills/rust-review/SKILL.md", Tokens: 5_000},
				},
			},
		},
	}
	panel.Update(view)
	if panel.Title != "Context Usage" {
		t.Fatalf("Title = %q, want %q", panel.Title, "Context Usage")
	}

	painter := &terminalui.Painter{}
	wide := ansi.Strip(strings.Join(panel.Render(painter, 116, 28), "\n"))
	for _, want := range []string{"gpt-5.4 (high)", "50.0k/200.0k tokens (25.0%)", "Notice at 50%", "Auto-compact at 180.0k", "Skill files", "/skills/rust-review/SKILL.md", "◉", "⊜", "□"} {
		if !strings.Contains(wide, want) {
			t.Fatalf("wide render missing %q:\n%s", want, wide)
		}
	}

	narrow := ansi.Strip(strings.Join(panel.Render(painter, 48, 30), "\n"))
	for _, want := range []string{"gpt-5.4 (high)", "Skill files", "◉", "□"} {
		if !strings.Contains(narrow, want) {
			t.Fatalf("narrow render missing %q:\n%s", want, narrow)
		}
	}

	action, _ := panel.Key("r")
	if action.Kind != sessionpresentation.PanelRefresh {
		t.Fatalf("Key(r) = %v, want PanelRefresh", action.Kind)
	}
}
