package terminalsession

import (
	"fmt"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	activitypresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

func numberedLines(n int) []string {
	lines := make([]string, n)
	for i := range lines {
		lines[i] = fmt.Sprintf("line-%02d", i)
	}
	return lines
}

func TestSelectionDragUpAtTopScreenEdgeScrollsAndExtends(t *testing.T) {
	lines := numberedLines(20)
	screen := make([]string, 10)
	copy(screen, lines[12:18])
	s := NewSelection(Surface{Rect: Rect{0, 0, 20, 6}, Rows: screen, ScreenEdges: true}, 6, 3)
	s.Document(lines, 12, 0)

	// Landing on row 0 selects row 0 without overshooting.
	s.Mouse(32, 2, 0, false)
	if s.Top() != 12 {
		t.Fatalf("initial arrival at y=0 scrolled prematurely: top=%d", s.Top())
	}

	now := time.Unix(100, 0)
	if s.Tick(now) {
		t.Fatal("first tick should only arm the edge-scroll delay")
	}
	if s.Tick(now.Add(selectionEdgeScrollDelay - time.Millisecond)) {
		t.Fatal("tick before delay should not scroll")
	}
	// Holding or wiggling horizontally at y=0 does not reset the armed timer.
	s.Mouse(32, 3, 0, false)
	if !s.Tick(now.Add(selectionEdgeScrollDelay)) {
		t.Fatal("expected tick after delay to scroll up")
	}
	if s.Top() != 11 {
		t.Fatalf("top=%d, want 11", s.Top())
	}
	if !s.Tick(now.Add(selectionEdgeScrollDelay + selectionEdgeScrollInterval)) {
		t.Fatal("expected subsequent tick to keep scrolling up")
	}
	if s.Top() != 10 {
		t.Fatalf("top=%d, want 10", s.Top())
	}

	// Moving back inside the pane stops auto-scroll immediately.
	s.Mouse(32, 0, 1, false)
	if s.Tick(now.Add(time.Second)) {
		t.Fatal("expected moving away from top edge to stop auto-scroll")
	}

	// Drag back to y=0, scroll one more line, then release.
	s.Mouse(32, 0, 0, false)
	s.Tick(now.Add(2 * time.Second))
	if !s.Tick(now.Add(2*time.Second + selectionEdgeScrollDelay)) {
		t.Fatal("expected re-entering y=0 to resume auto-scroll")
	}
	if s.Top() != 9 {
		t.Fatalf("top=%d, want 9", s.Top())
	}
	s.Mouse(0, 0, 0, true)
	if s.Tick(now.Add(3 * time.Second)) {
		t.Fatal("released selection must not auto-scroll")
	}
	got := s.Text()
	for _, want := range []string{"line-09", "line-10", "line-11", "line-12", "line-15"} {
		if !strings.Contains(got, want) {
			t.Fatalf("selection text missing %q:\n%s", want, got)
		}
	}
}

func TestSelectionHorizontalDragOnTopRowDoesNotAutoScroll(t *testing.T) {
	lines := numberedLines(20)
	screen := make([]string, 10)
	copy(screen, lines[10:16])
	s := NewSelection(Surface{Rect: Rect{0, 0, 20, 6}, Rows: screen, ScreenEdges: true}, 0, 0)
	s.Document(lines, 10, 0)

	s.Mouse(32, 6, 0, false)
	now := time.Unix(100, 0)
	s.Tick(now)
	if s.Tick(now.Add(time.Second)) || s.Top() != 10 {
		t.Fatalf("horizontal drag on top row scrolled: top=%d", s.Top())
	}
	s.Mouse(0, 6, 0, true)
	if got := s.Text(); got != "line-10" {
		t.Fatalf("got %q, want %q", got, "line-10")
	}
}

func TestSelectionDragUpWithPinnedHeadingStepsOneRowAtATime(t *testing.T) {
	lines := append([]string{"pinned-heading"}, numberedLines(20)...)
	screen := make([]string, 10)
	screen[0] = lines[0]
	copy(screen[1:6], lines[11:16])
	s := NewSelection(Surface{Rect: Rect{0, 0, 20, 6}, Rows: screen, ScreenEdges: true}, 4, 3)
	s.Document(lines, 10, 1)

	// Dragging from scrollable content onto the pinned heading scrolls up by 1
	// and moves the selection endpoint to the newly revealed top scrollable row,
	// not all the way to document row 0.
	s.Mouse(32, 0, 0, false)
	if s.Top() != 9 {
		t.Fatalf("top=%d, want 9", s.Top())
	}
	_, first, _, last := s.Ordered()
	if first != 10 || last != 13 {
		t.Fatalf("ordered rows = (%d, %d), want (10, 13)", first, last)
	}

	now := time.Unix(100, 0)
	s.Tick(now)
	if !s.Tick(now.Add(selectionEdgeScrollDelay)) {
		t.Fatal("expected tick to continue scrolling past pinned heading")
	}
	if s.Top() != 8 {
		t.Fatalf("top=%d, want 8", s.Top())
	}
	_, first, _, _ = s.Ordered()
	if first != 9 {
		t.Fatalf("first=%d, want 9", first)
	}

	// Starting a drag on the pinned heading itself should not scroll horizontally.
	headingSel := NewSelection(Surface{Rect: Rect{0, 0, 20, 6}, Rows: screen, ScreenEdges: true}, 0, 0)
	headingSel.Document(lines, 10, 1)
	headingSel.Mouse(32, 6, 0, false)
	if headingSel.Top() != 10 {
		t.Fatalf("dragging horizontally on pinned heading scrolled: top=%d", headingSel.Top())
	}
}

func TestSelectionDragDownPastPaneAutoScrollsOnTick(t *testing.T) {
	lines := numberedLines(20)
	screen := make([]string, 10)
	copy(screen, lines[0:6])
	s := NewSelection(Surface{Rect: Rect{0, 0, 20, 6}, Rows: screen, ScreenEdges: true}, 0, 1)
	s.Document(lines, 0, 0)

	// Dragging below the pane scrolls immediately by 1.
	s.Mouse(32, 6, 7, false)
	if s.Top() != 1 {
		t.Fatalf("top=%d, want 1", s.Top())
	}
	// Holding still below the pane continues scrolling on tick.
	now := time.Unix(100, 0)
	s.Tick(now)
	if !s.Tick(now.Add(selectionEdgeScrollDelay)) || s.Top() != 2 {
		t.Fatalf("expected tick to continue scrolling down, top=%d", s.Top())
	}
}

func TestDialogSelectionDragUpPastHeaderSyncsTop(t *testing.T) {
	var d Dialog
	var painter terminalui.Painter
	var page terminalui.DialogPage
	for _, line := range numberedLines(30) {
		page.Add(terminalui.DialogLine{Text: line})
	}
	d.SetDocument(page, d.Prepare(60, 14))
	rows := make([]string, 14)
	d.Paint(rows, Rect{W: 60, H: 14}, &painter)
	d.Key("\x1b[F")
	d.Paint(rows, Rect{W: 60, H: 14}, &painter)
	startTop := d.top
	if startTop == 0 {
		t.Fatal("fixture did not scroll dialog down")
	}

	body := d.bodyRect()
	d.Mouse(0, body.X+2, body.Y+2, false)
	// First body row (mouseY == 0) must not auto-scroll because the dialog header is above it.
	d.Mouse(32, body.X+2, body.Y, false)
	now := time.Unix(100, 0)
	d.TickSelection(now)
	if d.TickSelection(now.Add(time.Second)) || d.top != startTop {
		t.Fatalf("dialog scrolled on body row 0: top=%d want=%d", d.top, startTop)
	}

	// Dragging onto the dialog header (y < body.Y) scrolls immediately and continues on tick.
	d.Mouse(32, body.X+2, body.Y-1, false)
	if d.top != startTop-1 {
		t.Fatalf("dialog top=%d, want %d", d.top, startTop-1)
	}
	d.TickSelection(now)
	if !d.TickSelection(now.Add(selectionEdgeScrollDelay)) || d.top != startTop-2 {
		t.Fatalf("dialog tick did not scroll up: top=%d, want %d", d.top, startTop-2)
	}
}

func TestFrameSelectionDragUpPastTopOfTranscriptSelectsOffscreenLines(t *testing.T) {
	var main Main
	var prompts Prompts
	thread := sessionpresentation.Thread{ID: "main", Caller: "/root"}
	main.Update(sessionpresentation.View{Main: thread, Displayed: thread, Version: sessionpresentation.Version{Attachment: 1}})
	view := activityui.NewView()
	body := strings.Join(numberedLines(24), "\n")
	view.Update(&activitypresentation.Publication{Entries: []activitypresentation.Entry{{
		Seq: 1, Agent: "Main", Kind: "final", Text: body,
		Values: []activitypresentation.Value{{Kind: "text", Body: body, Source: 1}},
	}}}, activityui.Display{Caller: "/root"})
	painted := main.Render(view, &view.Painter, &prompts, MainOptions{Now: time.Unix(100, 0)}, 60, 12, 0)
	if view.FeedLines <= view.FeedRows || view.Offset == 0 {
		t.Fatalf("fixture did not leave lines offscreen above viewport: lines=%d rows=%d offset=%d", view.FeedLines, view.FeedRows, view.Offset)
	}
	var frame Frame
	if err := frame.Write(io.Discard, RenderedFrame{Rows: painted.Rows}, 60, false); err != nil {
		t.Fatal(err)
	}
	in := FrameInput{Main: &main, Transcript: view, Shell: &Shell{Layout: Layout{Main: Rect{0, 0, 60, 12}}}, Width: 60, Height: 12}
	pressed := frame.SelectionMouse(in, nil, Mouse{X: view.FeedLeft - 1 + 4, Y: view.FeedTop - 1 + 2})
	if pressed.Selection == nil || pressed.Selection.ScreenRows() == 0 {
		t.Fatal("transcript press did not retain offscreen rows")
	}
	s := pressed.Selection
	startTop := s.Top()
	if startTop == 0 {
		t.Fatal("expected scrolled transcript selection with offscreen rows above")
	}

	frame.SelectionMouse(in, s, Mouse{Button: 32, X: view.FeedLeft - 1, Y: 0})
	now := time.Unix(100, 0)
	s.Tick(now)
	if !s.Tick(now.Add(selectionEdgeScrollDelay)) {
		t.Fatal("expected transcript top-edge drag to scroll up on tick")
	}
	if s.Top() != startTop-1 {
		t.Fatalf("top=%d, want %d", s.Top(), startTop-1)
	}
	frame.SelectionMouse(in, s, Mouse{X: view.FeedLeft - 1, Y: 0, Release: true})
	wantOffscreen := fmt.Sprintf("line-%02d", startTop-1)
	if got := s.Text(); !strings.Contains(got, wantOffscreen) {
		t.Fatalf("copied text missing newly revealed offscreen line %q:\n%s", wantOffscreen, got)
	}
}
