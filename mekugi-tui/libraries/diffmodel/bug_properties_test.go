package diffmodel

import (
	"fmt"
	"math/rand/v2"
	"strings"
	"testing"
)

// Property test for 99b871f3be: LineCounts must accurately count added and removed lines
// for both bare unlocated "@@" hunks and numbered "@@ -a,b +c,d @@" hunks.
func TestPropLineCountsUnlocatedAndNumberedHunks(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x99b871f3, 0xbed174e1))
	for i := range 200 {
		bare := rng.IntN(2) == 0
		var b strings.Builder
		b.WriteString("update \"a.go\" -> \"a.go\"\n")
		hunkCount := rng.IntN(4) + 1
		wantAdd, wantRem := 0, 0
		for h := range hunkCount {
			if bare {
				b.WriteString("@@\n")
			} else {
				fmt.Fprintf(&b, "@@ -%d,3 +%d,3 @@\n", h*10+1, h*10+1)
			}
			lineCount := rng.IntN(12) + 1
			for range lineCount {
				switch rng.IntN(3) {
				case 0:
					b.WriteString("+added line\n")
					wantAdd++
				case 1:
					b.WriteString("-removed line\n")
					wantRem++
				default:
					b.WriteString(" context line\n")
				}
			}
		}
		rf := ReviewFile{BeforePath: "/ws/a.go", AfterPath: "/ws/a.go", Diff: b.String()}
		gotAdd, gotRem := rf.LineCounts()
		if gotAdd != wantAdd || gotRem != wantRem {
			t.Fatalf("case %d (bare=%v): LineCounts()=(%d,%d), want (%d,%d)", i, bare, gotAdd, gotRem, wantAdd, wantRem)
		}
	}
}

// Property test for 99b871f3be & 83fb89e8c5: ReviewFile.Action and UnifiedDiff never panic
// on arbitrary path combinations and diffs.
func TestPropReviewFileActionAndUnifiedDiffInvariants(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x83fb89e8, 0xc5123456))
	paths := []string{"", "/ws/a.go", "/ws/b.go", "/ws/dir/c.rs"}
	for i := range 200 {
		before := paths[rng.IntN(len(paths))]
		after := paths[rng.IntN(len(paths))]
		if before == "" && after == "" {
			after = "/ws/new.go"
		}
		rf := ReviewFile{
			BeforePath: before,
			AfterPath:  after,
			Diff:       "update \"a\" -> \"b\"\n@@ -1,1 +1,1 @@\n-old\n+new\n",
		}
		action := rf.Action()
		switch {
		case before == "":
			if action != ReviewAdd {
				t.Fatalf("case %d: got %q, want add", i, action)
			}
		case after == "":
			if action != ReviewDelete {
				t.Fatalf("case %d: got %q, want delete", i, action)
			}
		case before != after:
			if action != ReviewMove {
				t.Fatalf("case %d: got %q, want move", i, action)
			}
		default:
			if action != ReviewUpdate {
				t.Fatalf("case %d: got %q, want update", i, action)
			}
		}
		if action.Title() == "" {
			t.Fatalf("case %d: empty title for action %q", i, action)
		}
		_ = rf.UnifiedDiff()
	}
}

