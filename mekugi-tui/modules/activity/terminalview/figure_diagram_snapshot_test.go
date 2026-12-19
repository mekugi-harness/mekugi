package terminalview

import (
	"fmt"
	"testing"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotDiagram(t *testing.T) {
	for _, tc := range []struct{ name, title, graph string }{
		{"workflow-tree", "Voice workflow", `"nodes":[{"id":"a","label":"Record"},{"id":"b","label":"Transcribe"},{"id":"c","label":"Translate"},{"id":"d","label":"Save"}],"edges":[{"from":"a","to":"b"},{"from":"b","to":"c","label":"localize"},{"from":"b","to":"d"}]`},
		{"architecture-merge", "Event architecture", `"nodes":[{"id":"a","label":"Queue"},{"id":"b","label":"Webhook"},{"id":"c","label":"Store","detail":"Deduplicate incoming events"}],"edges":[{"from":"a","to":"c","label":"batch"},{"from":"b","to":"c","label":"live"}]`},
		{"decision-flow", "Release", `"nodes":[{"id":"a","label":"Ready?","role":"decision"},{"id":"b","label":"Ship","role":"outcome","tone":"positive"},{"id":"c","label":"Hold","tone":"warning"}],"edges":[{"from":"a","to":"b","label":"yes"},{"from":"a","to":"c","label":"no","style":"dashed"}]`},
		{"dense-edge-list", "Pipeline", `"nodes":[{"id":"a","label":"Plan"},{"id":"b","label":"Build"},{"id":"c","label":"Test"},{"id":"d","label":"Ship"}],"edges":[{"from":"a","to":"b"},{"from":"b","to":"c"},{"from":"c","to":"d"},{"from":"a","to":"d","label":"docs"},{"from":"a","to":"d","label":"hotfix","style":"dashed"},{"from":"b","to":"d","label":"manual"}]`},
		{"isolated-detail", "Offline", `"nodes":[{"id":"a","label":"備份","detail":"本機檔案 👩‍💻 離線儲存，多語系逐字稿"}],"edges":[]`},
	} {
		f := &presentation.Figure{Heading: tc.title, Kind: "diagram", Frozen: `{"type":"diagram","version":2,"title":"` + tc.title + `",` + tc.graph + `}`}
		for _, width := range []int{76, 56, 40, 24} {
			rows := new(Painter).figureRows(f, width)
			for _, row := range rows {
				if ansi.StringWidth(row) > width {
					t.Fatalf("%d: %q", width, row)
				}
			}
			uisnapshot.AssertTerminal(t, fmt.Sprintf("testdata/snapshots/native-figure-diagram-%s-%d.txt", tc.name, width), rows, width)
		}
	}
}
