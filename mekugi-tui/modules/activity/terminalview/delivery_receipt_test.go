package terminalview

import (
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestUserMessageRendersDeliveryReceipts(t *testing.T) {
	now := time.Unix(1700000000, 0)
	stamp := now.Local().Format("15:04:05")

	for _, tc := range []struct {
		name       string
		status     string
		observed   time.Time
		wantLabel  string
		wantAbsent []string
	}{
		{name: "delivered with timestamp", status: "delivered", observed: now, wantLabel: "Delivered · " + stamp, wantAbsent: []string{"Read"}},
		{name: "read with timestamp", status: "read", observed: now, wantLabel: "Read · " + stamp, wantAbsent: []string{"Delivered"}},
		{name: "delivered without timestamp", status: "delivered", wantLabel: "Delivered", wantAbsent: []string{"Read", stamp}},
		{name: "cleared hides receipt", status: "", observed: now, wantLabel: stamp, wantAbsent: []string{"Delivered", "Read"}},
		{name: "unknown status ignored", status: "queued", observed: now, wantLabel: stamp, wantAbsent: []string{"queued", "Delivered", "Read"}},
	} {
		t.Run(tc.name, func(t *testing.T) {
			v := NewView()
			v.Conversation = true
			v.FeedOnly = true
			v.Painter.Theme = diffrender.DarkTheme

			entry := activity.Entry{
				Facts: activity.Facts{
					Seq:            1,
					Agent:          "You",
					Kind:           "user",
					Text:           "Check delivery receipt",
					Observed:       tc.observed,
					DeliveryStatus: tc.status,
				},
				Revision: 1,
			}
			v.Update(&activity.Publication{Entries: []activity.Entry{entry}}, Display{Caller: "/root"})
			rows := v.Render(80, 6, now.Add(time.Second))
			raw := strings.Join(rows, "\n")
			plain := ansi.Strip(raw)

			if !strings.Contains(plain, tc.wantLabel) {
				t.Fatalf("missing %q in:\n%s", tc.wantLabel, plain)
			}
			for _, absent := range tc.wantAbsent {
				if strings.Contains(plain, absent) {
					t.Fatalf("unexpected %q in:\n%s", absent, plain)
				}
			}
			if tc.status == "delivered" || tc.status == "read" {
				wantStyled := terminalui.Dim + strings.ToUpper(tc.status[:1]) + tc.status[1:] + terminalui.Undim
				if !strings.Contains(raw, wantStyled) {
					t.Fatalf("receipt not rendered with muted dim styling (%q) in:\n%q", wantStyled, raw)
				}
			}
		})
	}
}
