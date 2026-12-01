package terminalview

import (
	"fmt"
	"math/rand/v2"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	previewmodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/livepreview/preview"
)

// Property test for 99b871f3be: Provisional/unlocated live diffs (repeated placeholder @@ hunks,
// apply_patch anchors, narrow or wide terminal sizes) must render without error or panic.
func TestPropProvisionalLiveDiffNeverCrashesTerminal(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x99b871f3, 0x0000cafe))
	anchors := []string{"@@", "@@ func main()", "@@ -1,1 +1,1 @@", "@@ -1,1 +1,1 @@ repeat"}
	for i := range 200 {
		var diff strings.Builder
		hunks := rng.IntN(4) + 1
		for range hunks {
			diff.WriteString(anchors[rng.IntN(len(anchors))] + "\n")
			lines := rng.IntN(8) + 1
			for l := range lines {
				prefix := []string{" ", "+", "-"}[rng.IntN(3)]
				fmt.Fprintf(&diff, "%sline_%d_%d\n", prefix, i, l)
			}
		}
		pv := previewmodel.Preview{
			ID:            fmt.Sprintf("live-%d", i),
			Workspace:     "/workspace",
			Caller:        "/root",
			Status:        previewmodel.PreviewEdit,
			UnlocatedDiff: true,
			Files: []diffmodel.ReviewFile{{
				BeforePath: "/workspace/src/app.go",
				AfterPath:  "/workspace/src/app.go",
				Diff:       diff.String(),
			}},
		}
		width := rng.IntN(100) + 20
		height := rng.IntN(20) + 4
		view := PreviewView{Current: pv}
		rows, err := view.Render(t.Context(), "/workspace", diffrender.DarkTheme, width, height, PreviewMotion{})
		if err != nil {
			t.Fatalf("case %d (w=%d,h=%d): provisional live diff failed to render: %v", i, width, height, err)
		}
		if len(rows) == 0 {
			t.Fatalf("case %d: expected non-empty rendered rows", i)
		}
	}
}

// Property test for 83fb89e8c5: Numbered live diffs preserve source coordinates without error.
func TestPropLocatedLiveDiffPreservesCoordinates(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x83fb89e8, 0x0000beef))
	for i := range 200 {
		start := rng.IntN(200) + 1
		removed := rng.IntN(4) + 1
		added := rng.IntN(4) + 1
		var diff strings.Builder
		fmt.Fprintf(&diff, "--- a/file.go\n+++ b/file.go\n@@ -%d,%d +%d,%d @@\n", start, removed, start, added)
		for r := range removed {
			fmt.Fprintf(&diff, "-old_%d\n", r)
		}
		for a := range added {
			fmt.Fprintf(&diff, "+new_%d\n", a)
		}
		pv := previewmodel.Preview{
			ID:            fmt.Sprintf("coord-%d", i),
			Workspace:     "/workspace",
			Caller:        "/root",
			Status:        previewmodel.PreviewEdit,
			UnlocatedDiff: false,
			Files: []diffmodel.ReviewFile{{
				BeforePath: "/workspace/file.go",
				AfterPath:  "/workspace/file.go",
				Diff:       diff.String(),
			}},
		}
		rows, err := liveDiffPreviewRows(pv.Files[0], pv.Workspace, false)
		if err != nil {
			t.Fatalf("case %d (start=%d): liveDiffPreviewRows error: %v", i, start, err)
		}
		if len(rows) != removed+added {
			t.Fatalf("case %d: got %d rows, want %d", i, len(rows), removed+added)
		}
		if rows[0].Old != start {
			t.Fatalf("case %d: first removed row Old=%d, want %d", i, rows[0].Old, start)
		}
		if rows[removed].New != start {
			t.Fatalf("case %d: first added row New=%d, want %d", i, rows[removed].New, start)
		}
	}
}

