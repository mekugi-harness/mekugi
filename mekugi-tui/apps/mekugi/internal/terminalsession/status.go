// Source: apps/mekugi/internal/router/session_status_terminal.go:14:87@[ce8700a8].
package terminalsession

import (
	"fmt"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

func StatusText(label sessionpresentation.Label) string {
	text := label.Text
	if label.CompletionKnown {
		text += " in " + presentation.FormatDuration(label.Completion)
	}
	if label.FailureKnown {
		text += ": " + label.Failure
	}
	return text
}

// PaintSessionStatus consumes only detached values. Semantic precedence is
// already settled; terminal animation, sanitization and elapsed grammar stay here.
// Source: apps/mekugi/internal/router/app_server_ui.go:1554:1585@1145fbbc.
func PaintSessionStatus(theme diffrender.Theme, label sessionpresentation.Label, now time.Time, colors terminalui.Colors) string {
	full := StatusText(label)
	text := strings.ReplaceAll(textsanitize.Safe(full, false), "\n", " ")
	if text == "" {
		return ""
	}
	if label.Alert {
		return theme.Danger() + "✗ " + presentation.ErrorPreview(full) + terminalui.Reset
	}
	if label.Running {
		elapsed := time.Duration(0)
		if !label.Started.IsZero() {
			elapsed = max(0, now.Sub(label.Started))
		}
		painted := activityui.StatusPulse(text, now, colors)
		if label.Animation == sessionpresentation.Working {
			painted = activityui.ReasoningShimmer(text, elapsed, colors)
		}
		painted = "\x1b[39m◐ " + painted + terminalui.Reset
		if !label.Started.IsZero() {
			if elapsed := activityui.FormatLiveDuration(max(0, elapsed-label.Wait.Duration(now))); elapsed != "" {
				painted += terminalui.Dim + " " + elapsed + terminalui.Undim
			}
		}
		return painted
	}
	if label.Animation == sessionpresentation.Pulse {
		return activityui.StatusPulse(text, now, colors) + terminalui.Reset
	}
	return "\x1b[39m" + text + terminalui.Reset
}

// The running-process count is dark amber and underlined only while the
// pointer is over it.
// Source: apps/mekugi/internal/router/composer_notice.go:32:91@1145fbbc.
func paintMainStatus(theme diffrender.Theme, status sessionpresentation.MainStatus, runningAgents int, now time.Time, colors terminalui.Colors, clickable, processHover, agentHover bool) (string, Rect, Rect) {
	const separator = terminalui.Dim + " · " + terminalui.Undim
	var count, agents Rect
	label := PaintSessionStatus(theme, status.Composer, now, colors)
	if status.ComposerOverride {
		label = status.Composer.Text
	}
	if status.ShellMode {
		shell := theme.Danger() + "Shell Mode" + terminalui.Reset
		if label != "" {
			shell += separator + label
		}
		label = shell
	}
	if status.Away {
		if label != "" {
			label = "Away · " + label
		} else {
			label = "Away"
		}
	}
	if status.Processes > 0 {
		if label != "" {
			label += separator
		}
		text := fmt.Sprintf("%d running processes", status.Processes)
		if clickable {
			count = Rect{X: ansi.StringWidth(label), W: len(text), H: 1}
			if processHover {
				label += "\x1b[4m"
			}
		}
		ink := diffrender.RGB{R: 215, G: 135}
		if theme == diffrender.LightTheme {
			ink = diffrender.RGB{R: 134, G: 86, B: 16}
		}
		if !colors.HasBackground {
			colors.Background, colors.HasBackground = theme.Canvas().Background, true
		}
		colors.Foreground, colors.HasForeground = ink, true
		label += activityui.StatusPulse(text, now, colors) + terminalui.Reset
	}
	if runningAgents > 0 {
		if label != "" {
			label += separator
		}
		noun := "agents"
		if runningAgents == 1 {
			noun = "agent"
		}
		text := fmt.Sprintf("%d running %s", runningAgents, noun)
		if clickable {
			agents = Rect{X: ansi.StringWidth(label), W: len(text), H: 1}
			if agentHover {
				label += "\x1b[4m"
			}
		}
		label += theme.Accent() + text + terminalui.Reset
	}
	notice := PaintSessionStatus(theme, status.Feedback, now, colors)
	if notice == "" {
		return label, count, agents
	}
	if label == "" {
		return notice, count, agents
	}
	return label + separator + notice, count, agents
}

func MainStatusDetails(status sessionpresentation.MainStatus) string {
	var parts []string
	for _, detail := range status.Details {
		if text := StatusText(detail); text != "" {
			parts = append(parts, text)
		}
	}
	return strings.Join(parts, "\n")
}
