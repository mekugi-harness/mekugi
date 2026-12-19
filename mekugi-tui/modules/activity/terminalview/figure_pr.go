package terminalview

import (
	json "encoding/json/v2"
	"fmt"
	"regexp"
	"strings"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
)

var prCommit = regexp.MustCompile("^[0-9a-f]{7,64}$")

func (p *Painter) prRows(f *presentation.Figure, width int) []string {
	var d struct {
		Repo       string `json:"repo"`
		Number     uint64 `json:"number"`
		URL        string `json:"url"`
		State      string `json:"state"`
		Author     string `json:"author"`
		Head       string `json:"head"`
		Base       string `json:"base"`
		Commit     string `json:"commit"`
		ObservedAt *int64 `json:"observedAt"`
		Changes    *struct {
			Files     *uint64 `json:"files"`
			Additions *uint64 `json:"additions"`
			Deletions *uint64 `json:"deletions"`
			Commits   *uint64 `json:"commits"`
		} `json:"changes"`
		Review     string                      `json:"review"`
		Unresolved *uint64                     `json:"unresolved"`
		Checks     []statusItem                `json:"checks"`
		Counts     map[string]int              `json:"checkCounts"`
		Links      []presentation.FigureSource `json:"links"`
	}
	const maxSafe = 1<<53 - 1
	if json.Unmarshal([]byte(f.Frozen), &d) != nil || d.Number == 0 || d.Number > maxSafe ||
		len(d.Links) > 4 || (d.Commit != "" && !prCommit.MatchString(d.Commit)) ||
		(d.Unresolved != nil && *d.Unresolved > maxSafe) {
		return nil
	}
	owner, name, ok := strings.Cut(d.Repo, "/")
	if !ok || owner == "" || name == "" || strings.Contains(name, "/") || strings.ContainsAny(d.Repo, "\\?#") || statusText(d.Repo) != d.Repo || strings.Contains(d.Repo, " ") {
		return nil
	}
	switch d.State {
	case "open", "draft", "merged", "closed":
	default:
		return nil
	}
	switch d.Review {
	case "", "approved", "changes_requested", "required", "pending", "unknown":
	default:
		return nil
	}
	var lines []string
	write := func(s string) { lines = append(lines, strings.Split(ansi.Wrap(s, width, ""), "\n")...) }
	identity := fmt.Sprintf("%s #%d · %s", d.Repo, d.Number, d.State)
	if d.Author != "" {
		identity += " · " + statusText(d.Author)
	}
	write(identity)
	switch {
	case d.Head != "" && d.Base != "":
		write(statusText(d.Head) + " → " + statusText(d.Base))
	case d.Head != "":
		write("Head " + statusText(d.Head))
	case d.Base != "":
		write("Base " + statusText(d.Base))
	}
	if c := d.Changes; c != nil {
		if c.Files == nil || c.Additions == nil || c.Deletions == nil ||
			*c.Files > maxSafe || *c.Additions > maxSafe || *c.Deletions > maxSafe || (c.Commits != nil && *c.Commits > maxSafe) {
			return nil
		}
		stats := fmt.Sprintf("Files %d · +%d -%d", *c.Files, *c.Additions, *c.Deletions)
		if c.Commits != nil {
			stats += fmt.Sprintf(" · Commits %d", *c.Commits)
		}
		write(stats)
	}
	if d.Review != "" {
		write("Review: " + strings.ReplaceAll(d.Review, "_", " "))
	}
	if d.Unresolved != nil {
		write(fmt.Sprintf("Unresolved threads: %d", *d.Unresolved))
	}
	switch {
	case d.Checks == nil:
		if d.Counts != nil {
			return nil
		}
		write("Checks unknown")
	case len(d.Checks) == 0:
		if total, ok := d.Counts["total"]; !ok || total != 0 || len(d.Counts) != 9 {
			return nil
		}
		for state := range statusGlyphs {
			if n, ok := d.Counts[state]; !ok || n != 0 {
				return nil
			}
		}
		write("No checks reported")
	default:
		data := statusData{Layout: "summary", Items: d.Checks, Counts: d.Counts}
		for _, state := range statusOrder {
			if d.Counts[state] > 0 {
				data.Aggregate = state
				break
			}
		}
		rows := p.checkRows(data, width)
		if rows == nil {
			return nil
		}
		lines = append(lines, rows...)
	}
	if d.Commit != "" {
		write("Commit " + d.Commit)
	}
	if d.ObservedAt != nil {
		if *d.ObservedAt < 0 || *d.ObservedAt > maxSafe {
			return nil
		}
		write("Observed " + time.Unix(*d.ObservedAt, 0).UTC().Format("2006-01-02 15:04:05 UTC"))
	}
	return p.statusLinks(lines, append([]presentation.FigureSource{{Label: "PR", URL: d.URL}}, d.Links...), width)
}
