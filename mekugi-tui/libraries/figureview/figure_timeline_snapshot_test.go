package figureview

import (
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

const decisionSchedule = `{"axis":{"kind":"number","min":0,"max":20,"unit":"min","label":"Elapsed"},"lanes":[{"label":"Release","spans":[{"start":0,"end":5,"label":"Investigate"},{"start":5,"end":10,"state":"pending"},{"start":10,"end":15,"state":"blocked"},{"start":15,"end":20,"state":"running"}]},{"label":"Tests","spans":[{"start":0,"end":20,"state":"running"}]}],"markers":[{"at":15,"label":"Approved","tone":"success"}]}`
const buildSchedule = `{"axis":{"kind":"epoch_seconds","min":1704067200,"max":1704067260,"label":"Build"},"lanes":[{"label":"Linux","spans":[{"start":1704067200,"end":1704067230}]},{"label":"macOS","spans":[{"start":1704067210,"end":1704067260}]}]}`
const milestoneSchedule = `{"axis":{"kind":"number","min":0,"max":10,"label":"Day"},"lanes":[{"label":"Design","spans":[{"start":0,"end":4}]},{"label":"Build","spans":[{"start":3,"end":9}]}],"markers":[{"at":0,"label":"Kickoff"},{"at":4,"label":"Review"},{"at":10,"label":"Ship"}]}`

func TestUISnapshotTimeline(t *testing.T) {
	for _, tc := range []struct {
		name, title, raw string
		width            int
	}{
		{"decision", "Approval window", decisionSchedule, 76},
		{"concurrent", "Parallel builds", buildSchedule, 56},
		{"milestones", "Release plan", milestoneSchedule, 40},
		{"narrow", "Approval window", decisionSchedule, 24},
	} {
		p := painter{Painter: &terminalui.Painter{}}
		rows := p.figureRows(&Figure{Heading: tc.title, Kind: "timeline", Frozen: tc.raw}, tc.width)
		uisnapshot.AssertTerminal(t, "testdata/snapshots/native-figure-timeline-"+tc.name+".txt", rows, tc.width)
	}
}
