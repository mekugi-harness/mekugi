package figureview

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestSourceURLSurvivesWrapping(t *testing.T) {
	const link = "https://example.org/releases/42?os=linux&arch=amd64#build"
	f := &Figure{Sources: []FigureSource{{Label: "CI", URL: link}}}
	for _, width := range []int{76, 56, 40, 24} {
		p := painter{Painter: &terminalui.Painter{}}
		lines := p.finishFigure(nil, f, width)
		if strings.Join(lines[2:], "") != link {
			t.Fatal(lines)
		}
	}
}
