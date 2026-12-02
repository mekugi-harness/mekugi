package terminalview

import (
	"reflect"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"
	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
)

func TestTailRowsSkipsGaps(t *testing.T) {
	rows := []string{"one", "", "two", "│", "three", "", "four"}
	if tail, hidden := TailRows(rows, 3); !reflect.DeepEqual(tail, []string{"two", "three", "four"}) || hidden != 1 {
		t.Fatalf("tail = %q hidden %d", tail, hidden)
	}
	if tail, hidden := TailRows(rows[:1], 3); !reflect.DeepEqual(tail, []string{"one"}) || hidden != 0 {
		t.Fatalf("short tail = %q hidden %d", tail, hidden)
	}
}

func TestOutputRowsCountEarlierLinesInVerbColumn(t *testing.T) {
	var p Painter
	block := Block{Kind: "reads", Verb: "Read", Reads: []activitymodel.Read{{Path: "a.go"}}, Tail: []string{"one", "two", "three", "four", "five"}, TailOmitted: 7}
	plain := func(block Block) string {
		var rows []string
		for _, row := range p.Block(block, 60) {
			rows = append(rows, ansi.Strip(row))
		}
		return strings.Join(rows, "\n")
	}
	if got, want := plain(block), "Read   a.go\n+7     ┆ one\n       ┆ two\n       ┆ three\n       ┆ four\n       ┆ five"; got != want {
		t.Fatalf("open output =\n%s\nwant\n%s", got, want)
	}
	block.TailRows = 3
	if got, want := plain(block), "Read   a.go\n+9     ┆ three\n       ┆ four\n       ┆ five"; got != want {
		t.Fatalf("compact output =\n%s\nwant\n%s", got, want)
	}
	block.Collapsed = true
	// Read content counts its lines after its target, without a row of its own.
	if got, want := plain(block), "Read   a.go (12 lines)"; got != want {
		t.Fatalf("collapsed output =\n%s\nwant\n%s", got, want)
	}
	// A count wider than the verb column keeps its own row.
	block.Collapsed, block.TailRows, block.TailOmitted = false, 0, 1234567
	if got, want := plain(block), "Read   a.go\n       ┆ … 1234567 earlier lines\n       ┆ one"; !strings.HasPrefix(got, want) {
		t.Fatalf("wide count output =\n%s\nwant prefix\n%s", got, want)
	}
}

// A collapsed read's line count stays whole: its path gives way first, and
// the count takes the hover underline that opens it.
func TestCollapsedReadCountsLinesAfterTarget(t *testing.T) {
	var p Painter
	path := "internal/router/toolplugin/tests/tools.test.ts"
	block := Block{Kind: "reads", Verb: "Read", Reads: []activitymodel.Read{{Path: path, Ranges: []string{"1:85"}}}, Tail: make([]string, 84), Collapsed: true}
	rows := p.Block(block, 50)
	if got, want := ansi.Strip(strings.Join(rows, "\n")), "Read   …lugin/tests/tools.test.ts L1–85 (84 lines)"; got != want {
		t.Fatalf("fitted read = %q, want %q", got, want)
	}
	block.Hovered = true
	if row := p.Block(block, 50)[0]; !strings.Contains(row, "\x1b[4m(84 lines)") {
		t.Fatalf("hovered count is not underlined: %q", row)
	}
	skill := Block{Kind: "reads", Verb: "Skill", Reads: []activitymodel.Read{{Path: "frontend-design"}}, Tail: []string{"only"}, TailOmitted: 1, Collapsed: true}
	if got, want := ansi.Strip(strings.Join(p.Block(skill, 60), "\n")), "Skill  frontend-design (2 lines)"; got != want {
		t.Fatalf("skill read = %q, want %q", got, want)
	}
	op := Block{Kind: "op", Verb: "Read", Label: "not a target", Tail: []string{"a", "b"}, Collapsed: true}
	if got, want := ansi.Strip(strings.Join(p.Block(op, 60), "\n")), "Read   not a target (2 lines)"; got != want {
		t.Fatalf("unparsed read = %q, want %q", got, want)
	}
}

// A command's output gutter stays under the command when a wider neighbor
// pads the group's shared verb column.
func TestOutputRowsFollowPaddedVerbColumn(t *testing.T) {
	var p Painter
	ran := Block{Kind: "op", Verb: "Run", Label: "`python3 --version`", Tail: []string{"Python 3"}, TailOmitted: 2}
	for _, neighbor := range []Block{
		{Kind: "op", Verb: "Inspect", Label: "`command -v go`"},
		{Kind: "reads", Verb: "Skill", Reads: []activitymodel.Read{{Path: "mekugi-owners"}}},
		{Kind: "op", Verb: "List", Label: "`/tmp/x`"},
	} {
		for _, collapsed := range []bool{false, true} {
			ran.Collapsed = collapsed
			blocks := AlignVerbs([]Block{neighbor, ran})
			rows := p.Block(blocks[1], 60)
			command := strings.Index(ansi.Strip(rows[0]), "python3")
			for _, row := range rows[1:] {
				if gutter := strings.Index(ansi.Strip(row), "┆"); ansi.StringWidth(ansi.Strip(row)[:gutter]) != command {
					t.Fatalf("beside %s, gutter at %d, command at %d:\n%s", neighbor.Verb, gutter, command, ansi.Strip(strings.Join(rows, "\n")))
				}
			}
		}
	}
}
