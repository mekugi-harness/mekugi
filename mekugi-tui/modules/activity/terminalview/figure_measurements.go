package terminalview

import (
	json "encoding/json/v2"
	"fmt"
	"math"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type meterRange struct {
	Min float64  `json:"min"`
	Max *float64 `json:"max"`
}
type measureItem struct {
	Label          string      `json:"label"`
	Value          *float64    `json:"value"`
	Display        string      `json:"display"`
	Unit           *string     `json:"unit"`
	Interpretation string      `json:"interpretation"`
	Detail         string      `json:"detail"`
	Meter          *meterRange `json:"meter"`
	Scores         []*int      `json:"scores"`
}
type measurementData struct {
	Unit     string        `json:"unit"`
	Layout   string        `json:"layout"`
	Criteria []string      `json:"criteria"`
	Max      int           `json:"max"`
	Items    []measureItem `json:"items"`
	Labels   []string      `json:"labels"`
	Series   []struct {
		Name    string     `json:"name"`
		Values  []*float64 `json:"values"`
		Display []string   `json:"display"`
		Facts   []string   `json:"interpretations"`
	} `json:"series"`
}

func measureText(s string) string {
	return strings.Join(strings.Fields(textsanitize.Safe(s, false)), " ")
}

func measurementsRows(f *presentation.Figure, width int) []string {
	if f.Kind == "trend" {
		return nil
	}
	var d measurementData
	if json.Unmarshal([]byte(f.Frozen), &d) != nil {
		return []string{"Invalid measurement data"}
	}
	// Older v2 bars with only sources use the original presentation.
	if f.Kind == "bar" && len(f.Bars) > 0 && d.Labels == nil && d.Series == nil {
		plain := true
		for _, item := range d.Items {
			plain = plain && item.Interpretation == "" && item.Display == "" && item.Unit == nil
		}
		if plain {
			return nil
		}
	}
	lines := d.render(f.Kind, width)
	if len(lines) == 0 {
		return []string{"Invalid " + f.Kind + " data"}
	}
	return lines
}

func (d measurementData) render(kind string, width int) []string {
	if kind == "metrics" && d.Layout != "" && d.Layout != "strip" && d.Layout != "cards" && d.Layout != "auto" {
		return nil
	}
	var rows []string
	write := func(s string) { rows = append(rows, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	if kind == "ratings" {
		if d.Max < 2 || d.Max > 10 || len(d.Criteria) < 1 || len(d.Criteria) > 10 || len(d.Items) > 24 {
			return nil
		}
		labelWidth := 0
		for _, criterion := range d.Criteria {
			labelWidth = max(labelWidth, ansi.StringWidth(measureText(criterion)))
		}
		for _, item := range d.Items {
			if len(item.Scores) != len(d.Criteria) || measureText(item.Label) == "" {
				return nil
			}
			write(measureText(item.Label))
			for j, score := range item.Scores {
				name := measureText(d.Criteria[j])
				if name == "" {
					return nil
				}
				result := "Missing"
				if score != nil {
					if *score < 0 || *score > d.Max {
						return nil
					}
					result = fmt.Sprintf("%s%s %d/%d", strings.Repeat("■", *score), strings.Repeat("□", d.Max-*score), *score, d.Max)
				}
				gap := 2
				if 4+labelWidth+ansi.StringWidth(result) <= width {
					gap += labelWidth - ansi.StringWidth(name)
				}
				write("  " + name + strings.Repeat(" ", gap) + result)
			}
		}
		return rows
	}
	grouped := d.Series != nil || d.Labels != nil
	if grouped {
		n := len(d.Labels)
		if kind != "bar" || d.Items != nil || n == 0 || n > 32 || len(d.Series) == 0 || len(d.Series) > 6 || n*len(d.Series) > 128 {
			return nil
		}
		for i, label := range d.Labels {
			if measureText(label) == "" {
				return nil
			}
			for _, s := range d.Series {
				if len(s.Values) != n || len(s.Facts) != n || s.Display != nil && len(s.Display) != n {
					return nil
				}
				item := measureItem{Label: s.Name, Value: s.Values[i], Interpretation: s.Facts[i]}
				if s.Display != nil {
					if measureText(s.Display[i]) == "" {
						return nil
					}
					item.Display = s.Display[i]
				}
				d.Items = append(d.Items, item)
			}
		}
	} else if len(d.Items) > 64 || kind == "metrics" && len(d.Items) > 12 {
		return nil
	}
	var peak float64
	var negative, positive bool
	for _, it := range d.Items {
		if it.Value == nil || measureText(it.Label) == "" {
			return nil
		}
		negative = negative || *it.Value < 0
		positive = positive || *it.Value > 0
		peak = max(peak, math.Abs(*it.Value))
	}
	var strip []string
	compact := kind == "metrics" && d.Layout != "cards"
	for i, it := range d.Items {
		if grouped && i%len(d.Series) == 0 {
			write(measureText(d.Labels[i/len(d.Series)]))
		}
		value := *it.Value
		unit := d.Unit
		if it.Unit != nil {
			unit = *it.Unit
		}
		exact := strings.TrimSpace(strconv.FormatFloat(value, 'f', -1, 64) + " " + measureText(unit))
		if display := measureText(it.Display); display != "" && display != exact {
			exact = display + " (" + exact + ")"
		}
		switch it.Interpretation {
		case "favorable", "unfavorable":
			exact += " " + it.Interpretation
		case "neutral":
		default:
			return nil
		}
		line := measureText(it.Label) + "  " + exact
		strip = append(strip, line)
		if ansi.StringWidth(line) > width {
			write(measureText(it.Label))
			write(exact)
		} else {
			write(line)
		}
		if it.Detail != "" {
			write(measureText(it.Detail))
			compact = false
		}
		if kind == "bar" {
			span, origin := width-1, 0
			if negative {
				if positive {
					span /= 2
				}
				origin = span
			}
			fill := 0
			if peak > 0 {
				fill = int(math.Round(math.Abs(value) / peak * float64(span)))
			}
			left, right := 0, fill
			if value < 0 {
				left, right = fill, 0
			}
			rows = append(rows, strings.Repeat(" ", origin-left)+strings.Repeat("█", left)+"│"+strings.Repeat("█", right))
		} else if m := it.Meter; m != nil {
			compact = false
			if m.Max == nil || m.Min >= *m.Max || value < m.Min || value > *m.Max {
				return nil
			}
			scale := max(math.Abs(m.Min), math.Abs(*m.Max))
			fraction := (value/scale - m.Min/scale) / (*m.Max/scale - m.Min/scale)
			fill := int(math.Round(fraction * float64(width)))
			rows = append(rows, strings.Repeat("█", fill)+strings.Repeat("░", width-fill))
		}
	}
	if line := strings.Join(strip, "  |  "); compact && line != "" && ansi.StringWidth(line) <= width {
		return []string{line}
	}
	return rows
}
