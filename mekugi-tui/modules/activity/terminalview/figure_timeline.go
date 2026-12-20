package terminalview

import (
	"encoding/json/v2"
	"math"
	"slices"
	"strconv"
	"strings"
	"time"
	"unicode"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

type timelineData struct {
	Axis struct {
		Kind  string   `json:"kind"`
		Label string   `json:"label"`
		Min   *float64 `json:"min"`
		Max   *float64 `json:"max"`
		Unit  string   `json:"unit"`
	} `json:"axis"`
	Lanes []struct {
		Label string `json:"label"`
		Spans []struct {
			Start *float64 `json:"start"`
			End   *float64 `json:"end"`
			Label string   `json:"label"`
			State string   `json:"state"`
		} `json:"spans"`
	} `json:"lanes"`
	Markers []struct {
		At    *float64 `json:"at"`
		Label string   `json:"label"`
		Tone  string   `json:"tone"`
	} `json:"markers"`
}

func (d timelineData) valid() bool {
	a := d.Axis
	label := func(s string) bool { return strings.TrimSpace(s) != "" && strings.IndexFunc(s, unicode.IsControl) < 0 }
	coordinate := func(n *float64) bool {
		return n != nil && (a.Kind == "number" || (a.Kind == "epoch_seconds" && a.Unit == "" && *n >= 0 && math.Trunc(*n) == *n))
	}
	if !label(a.Label) || !coordinate(a.Min) || !coordinate(a.Max) || *a.Min >= *a.Max || (a.Unit != "" && !label(a.Unit)) || len(d.Lanes) < 1 || len(d.Lanes) > 16 || len(d.Markers) > 16 {
		return false
	}
	for _, m := range d.Markers {
		if !coordinate(m.At) || *m.At < *a.Min || *m.At > *a.Max || !label(m.Label) || !slices.Contains([]string{"", "neutral", "info", "success", "warning", "danger"}, m.Tone) {
			return false
		}
	}
	total := 0
	for _, l := range d.Lanes {
		total += len(l.Spans)
		if !label(l.Label) || l.Spans == nil || total > 128 {
			return false
		}
		last := *a.Min
		for _, s := range l.Spans {
			if !coordinate(s.Start) || !coordinate(s.End) || *s.Start < last || *s.Start >= *s.End || *s.End > *a.Max || (s.Label != "" && !label(s.Label)) || !slices.Contains([]string{"", "running", "pending", "blocked", "passed", "failed", "skipped", "cancelled", "unknown"}, s.State) {
				return false
			}
			last = *s.End
		}
	}
	return true
}

func timelineRows(f *presentation.Figure, width int) []string {
	var d timelineData
	var rows []string
	write := func(s string) { rows = append(rows, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	if json.Unmarshal([]byte(f.Frozen), &d) != nil || !d.valid() {
		write("Invalid timeline data")
		return rows
	}
	a := d.Axis
	lo, hi := *a.Min, *a.Max
	unit := a.Unit
	if a.Kind == "epoch_seconds" {
		unit = "s"
	}
	number := func(n float64) string { return strconv.FormatFloat(n, 'g', -1, 64) }
	at := func(n float64) string {
		if a.Kind == "number" {
			return strings.TrimSpace(number(n) + " " + unit)
		}
		if n > 8640000000000 {
			return number(n) + " s UTC"
		}
		return time.Unix(int64(n), 0).UTC().Format("2006-01-02 15:04:05 UTC")
	}
	write(a.Label + ": " + at(lo) + " → " + at(hi))
	labelWidth := 0
	for _, l := range d.Lanes {
		labelWidth = max(labelWidth, ansi.StringWidth(l.Label))
	}
	cols := width - labelWidth - 2
	chart := width >= 40 && cols >= 24 && !math.IsInf(hi-lo, 0)
	pos := func(n float64) int { return int(math.Round((n - lo) / (hi - lo) * float64(cols))) }
	for _, l := range d.Lanes {
		for _, s := range l.Spans {
			if chart && pos(*s.Start) == pos(*s.End) {
				chart = false
			}
		}
	}
	if chart {
		guide := []rune(strings.Repeat(" ", cols))
		for _, m := range d.Markers {
			guide[min(cols-1, pos(*m.At))] = '│'
		}
		if len(d.Markers) > 0 {
			write(strings.Repeat(" ", labelWidth+2) + strings.TrimRight(string(guide), " "))
		}
		for _, l := range d.Lanes {
			bar := slices.Clone(guide)
			for _, s := range l.Spans {
				for i := pos(*s.Start); i < pos(*s.End); i++ {
					bar[i] = '█'
					switch s.State {
					case "blocked":
						bar[i] = '┄'
					case "pending":
						bar[i] = '░'
					case "", "unknown":
						bar[i] = '▒'
					}
				}
			}
			write(strings.TrimRight(l.Label+strings.Repeat(" ", labelWidth+2-ansi.StringWidth(l.Label))+string(bar), " "))
		}
	}
	for _, m := range d.Markers {
		write("│ " + at(*m.At) + " · " + m.Label)
	}
	for _, l := range d.Lanes {
		if len(l.Spans) == 0 && !chart {
			write(l.Label + ": no intervals")
		}
		for _, s := range l.Spans {
			detail := l.Label
			if s.Label != "" {
				detail += " · " + s.Label
			}
			if s.State != "" {
				detail += " · " + s.State
			}
			duration := strings.TrimSpace(number(*s.End-*s.Start) + " " + unit)
			write(detail + ": " + at(*s.Start) + " → " + at(*s.End) + " (" + duration + ")")
		}
	}
	return rows
}
