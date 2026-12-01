package presentation

import (
	"fmt"
	"net/url"
	"strconv"
	"strings"
)

const detailSavedDiffPrefix = "mekugi:diff/"

// DetailTargetAction links a command operand to the workspace, Saved Diff, or both.
type DetailTargetAction struct {
	Label     string
	Path      string
	Ranges    []string
	Preview   bool
	SavedDiff bool
}

// ParseCommandRange parses a 1-based inclusive range like "1:20", "1-20", or "42".
func ParseCommandRange(raw string) (first, last int, ok bool) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return 0, 0, false
	}
	left, right, split := strings.Cut(raw, ":")
	if !split {
		left, right, split = strings.Cut(raw, "-")
	}
	first, err := strconv.Atoi(left)
	if err != nil || first < 1 || strconv.Itoa(first) != left {
		return 0, 0, false
	}
	if !split {
		return first, first, true
	}
	last, err = strconv.Atoi(right)
	if err != nil || last < first || strconv.Itoa(last) != right {
		return 0, 0, false
	}
	return first, last, true
}

// DetailFileLink formats an unambiguous local file:// URL with optional 1-based line range.
func DetailFileLink(absPath string, first, last int) string {
	u := &url.URL{Scheme: "file", Path: absPath}
	if first > 0 {
		if last > first {
			u.Fragment = fmt.Sprintf("L%d-L%d", first, last)
		} else {
			u.Fragment = fmt.Sprintf("L%d", first)
		}
	}
	return u.String()
}

// DetailSavedDiffLink encodes a Saved Diff jump destination for an absolute path.
func DetailSavedDiffLink(absPath string) string {
	return detailSavedDiffPrefix + url.QueryEscape(absPath)
}

// ParseDetailSavedDiffLink decodes a Saved Diff jump destination.
func ParseDetailSavedDiffLink(link string) (string, bool) {
	encoded, ok := strings.CutPrefix(link, detailSavedDiffPrefix)
	if !ok || encoded == "" {
		return "", false
	}
	path, err := url.QueryUnescape(encoded)
	if err != nil || path == "" {
		return "", false
	}
	return path, true
}

// DetailPage retains original operation identity independently of feed grouping.
// Output remains an identity within Source; the attached owner resolves its snapshot.
type DetailPage struct {
	Value
	ID          string
	DisplayPath string
	Revision    uint64
	// A command-run link selects combined output even when the feed shows segments.
	CombinedOutput bool `json:"-"`
	// PreparedSource links frozen contributed pages to the host observation
	// without allowing live source refresh to replace their original content.
	PreparedSource uint64
	ModelVisible   bool
	Prepared       *PreparedContent
	Targets        []DetailTargetAction `json:",omitempty"`
}

// DetailFile is supplied local source, after the application resolves and reads it.
// Source preserves original bytes for copying independently of display sanitization.
type DetailFile struct {
	Path, Source string
	AbsPath      string `json:"AbsPath,omitzero"`
	SavedDiff    bool   `json:"SavedDiff,omitzero"`
	First, Last  int
	ImagePath    string `json:"ImagePath,omitzero"` // Admitted raster source for native frontend acquisition.
}

// DetailSource joins an existing feed publication to admitted command facts.
// Streaming is the host phase projected by the adapter, not a rendering clock.
type DetailSource struct {
	Entry
	Command   *Command
	Streaming bool
}

// RefreshDetails follows retained sources without discarding a page whose feed
// entry aged out. Command membership follows observed boundaries, not display pace.
// Source: apps/mekugi/internal/router/output_dialog.go:364:426@6d403a5a.
func RefreshDetails(pages []DetailPage, sources map[uint64]DetailSource) []DetailPage {
	var refreshed []DetailPage
	seen := make(map[uint64]bool)
	for _, page := range pages {
		if page.Source != 0 && seen[page.Source] {
			continue
		}
		source, exists := sources[page.Source]
		if !exists || page.Source == 0 {
			refreshed = append(refreshed, page)
			continue
		}
		if page.CombinedOutput && source.Command != nil {
			page.Running = source.Command.Running
			page.Revision = source.Revision
			refreshed = append(refreshed, page)
			continue
		}
		if page.AttachmentID != "" || len(source.Values) == 1 && source.Values[0].Kind == "attachments" {
			for _, value := range source.Values {
				for _, current := range Originals(value) {
					if page.AttachmentID != "" && current.AttachmentID == page.AttachmentID || page.AttachmentID == "" && current.Operation == page.Operation {
						page.Value = current
						page.Source = source.Seq
						break
					}
				}
			}
			page.Revision = source.Revision
			refreshed = append(refreshed, page)
			continue
		}
		if source.Command != nil {
			if commands := source.Command.DetailValues(); len(commands) > 0 {
				for _, command := range DetailPages(commands) {
					command.Revision = source.Revision
					refreshed = append(refreshed, command)
				}
				seen[page.Source] = true
				continue
			}
			page.Approval = source.Command.Approval
		}
		if page.Hook != nil && len(source.Values) == 1 {
			page.Value = source.Values[0]
			page.Source = source.Seq
		} else if (page.Kind == "op" || page.Kind == "reads") && source.Command != nil {
			values := []Value{page.Value}
			source.Command.ApplyFacts(values)
			page.Value = values[0]
			page.Running = source.Command.Running
			if page.Output == 0 && len(source.Values) > 0 {
				page.Tail, page.TailOmitted, page.TailClipped = source.Values[0].Tail, source.Values[0].TailOmitted, source.Values[0].TailClipped
			}
		} else if page.Kind != "op" && page.Kind != "reads" {
			if page.Kind != "summary" && len(source.Values) == 1 || page.Kind == "summary" && page.Section < len(source.Values) {
				section := 0
				if page.Kind == "summary" {
					section = page.Section
				}
				current := source.Values[section]
				current.Source = page.Source
				if current.Verb == "" {
					current.Verb = page.Verb
				}
				page.Value = current
			}
			if source.Live {
				page.Live = source.Streaming
			}
		}
		page.Revision = source.Revision
		refreshed = append(refreshed, page)
	}
	return refreshed
}

// DetailPages expands canonical membership without creating another member tree.
// Source: apps/mekugi/internal/router/output_dialog.go:149:169,326:339@563f0c37.
func DetailPages(values []Value) []DetailPage {
	var pages []DetailPage
	for _, value := range values {
		for _, original := range Originals(value) {
			index := original.Operation
			kind := "p"
			if original.Output != 0 {
				kind, index = "o", original.Output
			} else if original.Kind == "summary" {
				index = original.Section + 1
			}
			if index == 0 {
				index = len(pages) + 1
			}
			id := strconv.FormatUint(original.Source, 10) + "/" + kind + strconv.Itoa(index)
			pages = append(pages, DetailPage{Value: original, ID: id})
		}
	}
	return pages
}
