package binding

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/presentation"
)

// DecodeUISpec isolates optional presentation from the file envelope. In
// particular, an unfamiliar element's props must not discard the raw diff,
// other files, or the known siblings of that element.
func DecodeUISpec(raw jsontext.Value) *presentation.UISpec {
	if len(raw) == 0 || raw.Kind() == 'n' {
		return nil
	}
	var spec presentation.UISpec
	if err := json.Unmarshal(raw, &spec, json.WithUnmarshalers(json.UnmarshalFunc(decodeUIElement))); err != nil {
		var fallback struct {
			Text string `json:"fallbackText"`
		}
		_ = json.Unmarshal(raw, &fallback)
		return &presentation.UISpec{FallbackText: fallback.Text}
	}
	return &spec
}

func decodeUIElement(data []byte, element *presentation.UIElement) error {
	rows := json.UnmarshalFunc(func(data []byte, row *presentation.UIRow) error {
		if jsontext.Value(data).Kind() == '[' {
			return json.Unmarshal(data, &row.Cells)
		}
		return json.Unmarshal(data, row)
	})
	if err := json.Unmarshal(data, element, json.WithUnmarshalers(rows)); err != nil {
		// Keep the title even for future visualization props with arbitrary
		// shapes. An empty type takes the renderer's unsupported path.
		var summary struct {
			Type  string `json:"type"`
			Props struct {
				Title string `json:"title"`
			} `json:"props"`
		}
		_ = json.Unmarshal(data, &summary)
		*element = presentation.UIElement{Props: presentation.UIProps{Title: summary.Props.Title}}
		// BarChart's numeric rows are WebUI-only. Keep the recognized
		// type so the terminal can show its complete generated summary.
		if summary.Type == "BarChart" || summary.Type == "FlowDiagram" || summary.Type == "LineChart" {
			element.Type = summary.Type
		}
	}
	return nil
}
