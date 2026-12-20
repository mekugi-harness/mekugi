package terminalsession

import (
	"io"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/figureview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activitypresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

func TestCommonPathSelectionCopiesOriginalOperands(t *testing.T) {
	for _, command := range []string{"cat", "rg needle", "ls", "rg --files"} {
		source := command + " src/one.go src/two.go"
		var blocks []activityui.Block
		for _, content := range feed.ParseOperations(activitypresentation.ShellSource(source, "/workspace")) {
			blocks = append(blocks, activityui.Block{Content: content})
		}
		blocks = activityui.MergeTargets(activityui.GroupOperations(blocks))
		blocks[0].Duration, blocks[0].Workdir, blocks[0].ShowWorkdir = time.Second, "/workspace", true
		blocks[0].Approval = "Approved"
		p := activityui.Painter{
			CopySource: true}
		rows := p.Block(blocks[0], 100)
		copyRows := make([][]terminalui.CopySpan, len(rows))
		for i := range rows {
			rows[i], copyRows[i] = terminalui.ExtractCopy(rows[i])
		}
		selection := NewSelection(Surface{Rect: Rect{W: 100, H: len(rows)}, Rows: rows, CopySource: copyRows}, 0, 0)
		selection.Move(99, len(rows)-1, true)
		got := selection.Text()
		if !strings.Contains(got, "src/one.go") || !strings.Contains(got, "src/two.go") || strings.ContainsAny(got, "{}") || command == "rg needle" && !strings.Contains(got, "needle") {
			t.Errorf("%s copied %q", source, got)
		}
		for _, suffix := range []string{"/workspace", "1s", "Approved"} {
			if !strings.Contains(got, suffix) {
				t.Errorf("%s copy lost %q: %q", source, suffix, got)
			}
			plain := ansi.Strip(rows[0])
			column := ansi.StringWidth(plain[:strings.Index(plain, suffix)])
			selection := NewSelection(Surface{Rect: Rect{W: 100, H: len(rows)}, Rows: rows, CopySource: copyRows}, column, 0)
			selection.Move(column+len(suffix)-1, 0, true)
			if got := selection.Text(); got != suffix {
				t.Errorf("%s suffix copied %q, want %q", source, got, suffix)
			}
		}
	}
}

func TestComposerSelectionOffscreenSecretRemainsMasked(t *testing.T) {
	var main Main
	view := activityui.NewView()
	text := strings.Repeat("secret\n", 19) + "secret"
	painted := main.layout(mainInput{Draft: composer.Draft{Text: text}, Secret: true}, &view.Painter, 40, 12, 0)
	var frame Frame
	if err := frame.Write(io.Discard, RenderedFrame{Rows: painted.Rows, composer: painted.composer}, 40, false); err != nil {
		t.Fatal(err)
	}
	in := FrameInput{Main: &main, Transcript: view, Shell: &Shell{Layout: Layout{Main: Rect{W: 40, H: 12}}}, Width: 40, Height: 12}
	r := main.ComposerRect
	result := frame.SelectionMouse(in, nil, Mouse{X: r.X + 5, Y: r.Y + r.H - 1})
	if result.Selection == nil || result.Selection.ScreenRows() == 0 {
		t.Fatal("secret composer did not retain masked offscreen rows")
	}
	s := result.Selection
	s.ScrollKey("\x1b[H")
	s.Mouse(0, r.X, r.Y, true)
	if got, want := s.Text(), strings.ReplaceAll(text, "secret", "••••••"); got != want {
		t.Fatalf("secret selection copied %q, want masked rows", got)
	}
}

func TestFrozenSelectionRequestsUpdatedOutput(t *testing.T) {
	var main Main
	var prompts Prompts
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	main.Update(sessionpresentation.View{Main: thread, Displayed: thread, Version: sessionpresentation.Version{Attachment: 1}})
	view := activityui.NewView()
	view.Expansion = 2
	publication := activitypresentation.Publication{Entries: []activitypresentation.Entry{{
		Seq: 7, Agent: "Main", Kind: "tool", Text: "command", Outputs: map[int]int{1: 2},
		Values: []activitypresentation.Value{{Kind: "op", Verb: "Run", Label: "printf retained", Source: 7, Output: 1, Exited: true, Tail: []string{"tail"}, TailOmitted: 1}},
	}, {
		Seq: 8, Agent: "Main", Kind: "text", Text: strings.Repeat("recent line\n", 12),
		Values: []activitypresentation.Value{{Kind: "text", Body: strings.Repeat("recent line\n", 12), Source: 8}},
	}}}
	view.Update(new(publication), activityui.Display{Caller: "/root"})
	painted := main.Render(view, &view.Painter, &prompts, MainOptions{Now: time.Unix(100, 0)}, 60, 8, 0)
	for _, demand := range painted.Demands {
		view.Hydrate([]activitypresentation.OutputResult{{Demand: demand, View: feed.OutputView{Lines: []string{"old retained line", "tail"}}}})
	}
	painted = main.Render(view, &view.Painter, &prompts, MainOptions{Now: time.Unix(100, 0)}, 60, 8, 0)
	if len(painted.Demands) != 0 || view.FeedLines <= view.FeedRows {
		t.Fatalf("fixture did not leave older output offscreen: demands=%v lines=%d rows=%d", painted.Demands, view.FeedLines, view.FeedRows)
	}
	var frame Frame
	if err := frame.Write(io.Discard, RenderedFrame{Rows: painted.Rows}, 60, false); err != nil {
		t.Fatal(err)
	}
	// Source publication can advance between delivery and the next pointer event.
	publication.Entries = slices.Clone(publication.Entries)
	publication.Entries[0].Revision++
	publication.Entries[0].Outputs = map[int]int{1: 3}
	view.Update(new(publication), activityui.Display{Caller: "/root"})
	in := FrameInput{Main: &main, Transcript: view, Shell: &Shell{Layout: Layout{Main: Rect{0, 0, 60, 8}}}, Width: 60, Height: 8}
	mouse := Mouse{X: view.FeedLeft - 1, Y: view.FeedTop - 1}
	result := frame.SelectionMouse(in, nil, mouse)
	if !result.Handled || len(result.Demands) == 0 {
		t.Fatal("frozen capture did not request its offscreen output")
	}
	results := make([]activitypresentation.OutputResult, len(result.Demands))
	for i, demand := range result.Demands {
		if demand.Source != 7 || demand.Output != 1 || demand.Version != 3 {
			t.Fatalf("wrong retained target: %+v", demand)
		}
		results[i] = activitypresentation.OutputResult{Demand: demand, View: feed.OutputView{Lines: []string{"retained first line", "tail"}}}
	}
	// Asynchronous acquisition retains the original feed even if the live
	// publication advances and invalidates the demanded output in that view.
	publication.Entries = slices.Clone(publication.Entries)
	publication.Entries[0].Revision++
	publication.Entries[0].Outputs = map[int]int{1: 4}
	publication.Entries[1].Values = []activitypresentation.Value{{Kind: "text", Body: "replacement feed", Source: 8}}
	view.Update(new(publication), activityui.Display{Caller: "/root"})
	if !result.Selection.CompleteCapture(results) || !strings.Contains(strings.Join(result.Selection.Rows, "\n"), "retained first line") || strings.Contains(strings.Join(result.Selection.Rows, "\n"), "replacement feed") {
		t.Fatalf("frozen capture lost hydrated content: %+v", result)
	}
}

func TestSelectionTargetRetainsPressedIdentity(t *testing.T) {
	var main Main
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	v := sessionpresentation.View{Main: thread, Displayed: thread, Info: sessionpresentation.MainInfo{Workspace: "/original"}, Version: sessionpresentation.Version{Attachment: 7, Revision: 1}}
	main.Update(v)
	view := activityui.NewView()
	view.FeedLeft, view.FeedTop, view.FeedRight, view.FeedRows = 1, 1, 20, 1
	view.FeedQuestions = []uint64{11}
	var frame Frame
	if err := frame.Write(io.Discard, RenderedFrame{Rows: []string{"question", ""}, Source: SourceContext{Attachment: 7, Thread: "main", Workspace: "/original"}}, 20, false); err != nil {
		t.Fatal(err)
	}
	in := FrameInput{Main: &main, Transcript: view, Shell: &Shell{Layout: Layout{Main: Rect{0, 0, 20, 1}}}, Width: 20, Height: 2}
	v.Version = sessionpresentation.Version{Attachment: 8, Revision: 5}
	v.Info.Workspace = "/replacement"
	main.Update(v)
	pressed := frame.SelectionMouse(in, nil, Mouse{X: 1})
	if pressed.Selection == nil {
		t.Fatal("press did not retain its target")
	}
	view.FeedQuestions = []uint64{22}
	released := frame.SelectionMouse(in, pressed.Selection, Mouse{X: 1, Release: true})
	if !released.Handled || released.Selection != nil || released.Target.Version != (sessionpresentation.Version{Attachment: 7, Revision: 5}) || released.Target.Entry != 11 || released.Target.Workspace != "/original" || released.Target.Thread != "main" {
		t.Fatalf("press retargeted: %+v", released)
	}
}

func TestSelectionTargetRetainsPaintedCommandOutput(t *testing.T) {
	var main Main
	var prompts Prompts
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	main.Update(sessionpresentation.View{Main: thread, Displayed: thread, Version: sessionpresentation.Version{Attachment: 1}})
	view := activityui.NewView()
	view.Expansion = 2
	publication := activitypresentation.Publication{Entries: []activitypresentation.Entry{{
		Seq: 7, Agent: "Main", Kind: "command",
		Values: []activitypresentation.Value{
			{Kind: "op", Verb: "Run", Code: "echo first", Operation: 1},
			{Kind: "op", Verb: "Run", Code: "echo second", Operation: 2},
			{Kind: "op", Verb: "Run", Label: "combined output", Operation: 3, Output: 1},
		},
	}}}
	view.Update(new(publication), activityui.Display{Caller: "/root"})
	painted := main.Render(view, &view.Painter, &prompts, MainOptions{Now: time.Unix(100, 0)}, 60, 12, 0)
	y := slices.IndexFunc(painted.Rows, func(row string) bool { return strings.Contains(ansi.Strip(row), "combined output") })
	if y < 0 {
		t.Fatalf("combined output row not painted:\n%s", strings.Join(painted.Rows, "\n"))
	}
	snippet := view.FeedSnippets[y-view.FeedTop+1]
	if _, ok := view.SnippetBlock(snippet); !ok {
		t.Fatal("combined output row had no cached block")
	}
	var frame Frame
	if err := frame.Write(io.Discard, RenderedFrame{Rows: painted.Rows}, 60, false); err != nil {
		t.Fatal(err)
	}
	publication.Entries = slices.Clone(publication.Entries)
	publication.Entries[0].Revision++
	view.Update(new(publication), activityui.Display{Caller: "/root"})
	if _, ok := view.SnippetBlock(snippet); ok {
		t.Fatal("publication did not invalidate the live run")
	}
	view.PointSnippet('\r', y+1, view.FeedLeft)
	if view.Opening.Snippet != snippet || view.Opening.Detail.Output != 1 {
		t.Fatalf("direct click lost combined output target: %+v", view.Opening)
	}
	in := FrameInput{Main: &main, Transcript: view, Shell: &Shell{Layout: Layout{Main: Rect{0, 0, 60, 12}}}, Width: 60, Height: 12}
	mouse := Mouse{X: view.FeedLeft - 1, Y: y}
	pressed := frame.SelectionMouse(in, nil, mouse)
	if pressed.Selection == nil {
		t.Fatal("click did not retain the painted row")
	}
	mouse.Release = true
	released := frame.SelectionMouse(in, pressed.Selection, mouse)
	if detail := released.Target.Detail; released.Target.Snippet != snippet || detail.Source != 7 || detail.Operation != 3 || detail.Output != 1 || len(detail.Sources) != 0 {
		t.Fatalf("click lost combined output target: %+v", released.Target)
	}
}

func TestWrappedCardLinkSelection(t *testing.T) {
	const link = "https://example.org/docs/long/path/to/a/release?os=linux#part"
	const item = `{"title":"Recorder","links":[{"label":"Docs","url":"` + link + `"}]}`
	for _, tc := range []struct {
		name, items          string
		width, column, cells int
	}{
		{"single", item, 24, 0, 24},
		{"left", item + "," + item, 56, 0, 26},
		{"right", item + "," + item, 56, 29, 26},
		{"neighbor", item + `,{"title":"Studio","headline":"Offline","description":"Local recording"}`, 56, 0, 26},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := &figureview.Figure{Kind: "cards", Heading: "Tools", Frozen: `{"layout":"compare","items":[` + tc.items + `]}`}
			p := activityui.Painter{CopySource: true}
			rows := p.Block(activityui.Block{Figure: f}, tc.width)
			surface := Surface{Rect: Rect{W: tc.width, H: len(rows)}, Rows: rows, CopySource: make([][]terminalui.CopySpan, len(rows))}
			first := -1
			for i, row := range rows {
				rows[i], surface.CopySource[i] = terminalui.ExtractCopy(row)
				if strings.HasPrefix(ansi.Strip(ansi.Cut(rows[i], tc.column, tc.column+tc.cells)), "https://") {
					first = i
				}
			}
			if first < 0 {
				t.Fatal(rows)
			}
			selection := NewSelection(surface, tc.column, first)
			selection.Move(tc.column+(len(link)-1)%tc.cells, first+(len(link)-1)/tc.cells, true)
			if got := selection.Text(); got != link {
				t.Fatalf("copied %q, want %q", got, link)
			}
			if tc.name == "neighbor" {
				selection = NewSelection(surface, 29, first)
				selection.Move(55, first, true)
				if got := selection.Text(); got != "Local recording" {
					t.Fatalf("neighbor copied %q", got)
				}
			}
		})
	}
}
