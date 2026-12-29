package terminalsession

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotFeatureInvocations(t *testing.T) {
	snap := sessionpresentation.FeatureSnapshot{Threads: []string{"review"}}
	snap.Self.Invocations = map[string]uint64{"helper.mcat": 3, "js.utils.replaceText": 2, "tool.title": 1, "ui.Badge": 2}
	snap.Descendants.Invocations = map[string]uint64{"tool.cd": 1, "tool.repair": 1, "ui.Badge": 3}
	var panel StatusPanel
	panel.Update(sessionpresentation.View{Panel: &sessionpresentation.PanelView{
		Session: true, FeatureFields: sessionpresentation.FeatureFields("Main", snap),
	}})
	panel.Key("\t")
	panel.Top = 38
	rows := panel.Render(&terminalui.Painter{}, 72, 22)
	uisnapshot.Assert(t, "testdata/snapshots/feature_invocations.txt", strings.Join(rows, "\n"))
}
