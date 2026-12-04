package launch

import (
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
	changes "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

func TestDirectNativeEditReceiptCollapsesExternalAndEphemeralFiles(t *testing.T) {
	files := []nativeCapturedFile{
		{
			path:    "/repo/main.go",
			scope:   "workspace",
			added:   3,
			removed: 1,
			chunk: changes.Chunk{
				Workspace: "/repo",
				Review:    diffmodel.ReviewFile{BeforePath: "/repo/main.go", AfterPath: "/repo/main.go"},
				Origin:    changes.Origin{Change: "amber1", Source: "mchanges apply"},
			},
		},
		{
			path:  "/home/user/.local/state/agent-work/note.md",
			scope: "external",
			chunk: changes.Chunk{
				Workspace: "/repo",
				Review:    diffmodel.ReviewFile{AfterPath: "/home/user/.local/state/agent-work/note.md"},
				Origin:    changes.Origin{Change: "amber1", Source: "mchanges apply"},
			},
		},
		{
			path:  "/tmp/scratch.txt",
			scope: "ephemeral",
			chunk: changes.Chunk{
				Workspace: "/repo",
				Review:    diffmodel.ReviewFile{AfterPath: "/tmp/scratch.txt"},
				Origin:    changes.Origin{Change: "amber1", Source: "mchanges apply"},
			},
		},
	}

	receipt := nativeEditReceipt{files: files}
	receipt.project()
	if len(receipt.edits) != 1 || receipt.edits[0].Path != files[0].path || receipt.edits[0].Label != "`main.go` +3 -1" {
		t.Fatalf("unexpected workspace rows: %+v", receipt.edits)
	}
	got := receipt.external
	if len(got) != 1 || got[0].Verb != "Captured" || got[0].Label != "2 external files" || got[0].Note != "mchanges amber1 --summary" {
		t.Fatalf("unexpected collapsed external row: %+v", got)
	}
}
