package terminalview

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

func TestSourceURLSurvivesWrapping(t *testing.T) {
	const link = "https://example.org/releases/42?os=linux&arch=amd64#build"
	f := &presentation.Figure{Sources: []presentation.FigureSource{{Label: "CI", URL: link}}}
	for _, width := range []int{76, 56, 40, 24} {
		var p Painter
		lines := p.finishFigure(nil, f, width)
		if strings.Join(lines[2:], "") != link {
			t.Fatal(lines)
		}
	}
}
