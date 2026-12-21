package figureview

import (
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotNativeFigureSteps(t *testing.T) {
	for _, tc := range []struct {
		name  string
		width int
		items string
	}{
		{"command-transformation", 76, `[
 {"title":"Original","code":"git status"},
 {"title":"Add a directory","code":"git status -C src","tone":"error","diagnostic":"unknown switch 'C'"},
 {"title":"Move the flag before the subcommand","code":"git -C src status"}]`},
		{"incorrect-corrected", 40, `[
 {"title":"Incorrect","code":"docker run alpine --rm","text":"Put run options before the image.","tone":"warning"},
 {"title":"Corrected","code":"docker run --rm alpine","tone":"success"}]`},
		{"long-command", 24, `[{"title":"Find the release","code":"git log --format='%h %s' --grep='東京のリリース 👩‍💻' --all"}]`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := painter{Painter: &terminalui.Painter{}}
			f := &Figure{Kind: "steps", Heading: "Command order", Frozen: `{"version":1,"type":"steps","title":"Command order","items":` + tc.items + `}`}
			uisnapshot.AssertTerminal(t, "testdata/snapshots/native-figure-steps-"+tc.name+".txt", p.figureRows(f, tc.width), tc.width)
		})
	}
}
