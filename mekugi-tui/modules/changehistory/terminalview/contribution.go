package terminalview

import (
	"slices"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

// PublishReview applies the detached owner publication without opening its store.
func (c *Pane) PublishReview(view presentation.ReviewView) {
	if view.Revision == c.publicationRevision && view.Failure == c.failure && view.Workspace == c.workspace {
		return
	}
	if view.Workspace != c.workspace {
		c.Reset()
		c.SetWorkspace(view.Workspace)
	}
	c.publicationRevision, c.failure = view.Revision, view.Failure
	if view.Failure != "" {
		// A transport-capacity projection hides the pane, not its selection.
		c.dirty = true
		return
	}
	if len(c.review.Turns) == 0 {
		c.followLatest = true
	}
	c.review = view
	turn := c.turn
	if len(view.Turns) == 0 {
		turn = ""
	} else if c.followLatest || turn != "" && c.turnIndex() < 0 {
		turn = view.Turns[0].ID
	}
	c.showTurn(turn)
}

func (c *Pane) turnIndex() int {
	return slices.IndexFunc(c.review.Turns, func(t presentation.Turn) bool { return t.ID == c.turn })
}

func (c *Pane) showTurn(turn string) {
	if turn != c.turn {
		c.loaded, c.catalogCounts, c.isolatedKey = nil, nil, ""
		c.view = View{Scroll: make(map[string]int), View: presentation.View{Caller: c.view.Caller}}
		c.navigation.Changes.Target = presentation.ChangeTarget{}
		c.back = paneBack{}
		c.turn = turn
		c.layoutDirty = true
	}
	publication := c.review.Publication
	if turn != "" {
		publication = presentation.Publication{}.With(presentation.TurnFiles(publication.Files, turn))
	}
	c.Update(publication, c.review.Coverage)
}

func (c *Pane) selectTurn(index int) {
	if len(c.review.Turns) == 0 {
		return
	}
	c.followLatest = index == 0
	if index < 0 {
		c.showTurn("")
	} else {
		c.showTurn(c.review.Turns[min(index, len(c.review.Turns)-1)].ID)
	}
}
