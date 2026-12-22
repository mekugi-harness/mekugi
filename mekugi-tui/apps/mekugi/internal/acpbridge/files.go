package acpbridge

import (
	"cmp"
	"context"
	json "encoding/json/v2"
	"io/fs"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"time"
)

const (
	filesSearchTimeout    = 2 * time.Second
	filesSearchMaxVisited = 20_000
	filesSearchDefaultMax = 40
	filesSearchHardMax    = 100
)

var skippedSearchDirs = map[string]bool{
	".git":          true,
	".hg":           true,
	".svn":          true,
	"node_modules":  true,
	"target":        true,
	".venv":         true,
	"venv":          true,
	"__pycache__":   true,
	".svelte-kit":   true,
	".next":         true,
	".nuxt":         true,
	"dist":          true,
	"build":         true,
	".cache":        true,
	".kagami":       true,
	".worktrees":    true,
	"storybook-out": true,
}

func (b *Bridge) handleFilesSearch(client *wsClient, msg rpcMessage) {
	var params struct {
		Cwd   string `json:"cwd"`
		Query string `json:"query"`
		Limit int    `json:"limit,omitempty"`
	}
	if len(msg.Params) > 0 {
		if err := json.Unmarshal(msg.Params, &params); err != nil {
			if len(msg.ID) > 0 {
				b.sendError(client, msg.ID, -32602, "invalid bridge/files/search params")
			}
			return
		}
	}

	cwd := strings.TrimSpace(params.Cwd)
	if cwd == "" {
		for _, id := range b.agentOrder {
			if candidate := strings.TrimSpace(b.agents[id].cfg.DefaultCwd); candidate != "" {
				cwd = candidate
				break
			}
		}
	}
	if cwd == "" || !filepath.IsAbs(cwd) {
		if len(msg.ID) > 0 {
			b.sendError(client, msg.ID, -32602, "an absolute workspace cwd is required")
		}
		return
	}
	cwd = filepath.Clean(cwd)
	info, err := os.Stat(cwd)
	if err != nil || !info.IsDir() {
		if len(msg.ID) > 0 {
			b.sendError(client, msg.ID, -32602, "workspace directory does not exist")
		}
		return
	}

	limit := params.Limit
	if limit <= 0 {
		limit = filesSearchDefaultMax
	} else if limit > filesSearchHardMax {
		limit = filesSearchHardMax
	}

	searchCtx, cancel := context.WithTimeout(client.ctx, filesSearchTimeout)
	defer cancel()

	paths := searchWorkspaceFiles(searchCtx, cwd, strings.TrimSpace(params.Query), limit)
	if len(msg.ID) > 0 {
		type searchResult struct {
			Paths []string `json:"paths"`
		}
		b.sendResult(client, msg.ID, &searchResult{Paths: paths})
	}
}

type scoredFile struct {
	path  string
	score int
}

func searchWorkspaceFiles(ctx context.Context, root, query string, limit int) []string {
	q := strings.ToLower(strings.TrimPrefix(filepath.ToSlash(query), "./"))
	var matches []scoredFile
	visited := 0

	_ = filepath.WalkDir(root, func(path string, d fs.DirEntry, err error) error {
		if err != nil {
			if d != nil && d.IsDir() {
				return filepath.SkipDir
			}
			return nil
		}
		if ctx.Err() != nil {
			return fs.SkipAll
		}
		if path == root {
			return nil
		}
		name := d.Name()
		if d.IsDir() {
			if skippedSearchDirs[name] {
				return filepath.SkipDir
			}
			return nil
		}
		visited++
		if visited > filesSearchMaxVisited {
			return fs.SkipAll
		}
		rel, relErr := filepath.Rel(root, path)
		if relErr != nil || rel == "." {
			return nil
		}
		relSlash := filepath.ToSlash(rel)
		if q == "" {
			matches = append(matches, scoredFile{path: relSlash, score: 100})
			if len(matches) >= limit*4 {
				return fs.SkipAll
			}
			return nil
		}
		if score, ok := scoreFilePath(relSlash, q); ok {
			matches = append(matches, scoredFile{path: relSlash, score: score})
		}
		return nil
	})

	slices.SortFunc(matches, func(a, b scoredFile) int {
		if c := cmp.Compare(a.score, b.score); c != 0 {
			return c
		}
		if c := cmp.Compare(len(a.path), len(b.path)); c != 0 {
			return c
		}
		return cmp.Compare(a.path, b.path)
	})

	if len(matches) > limit {
		matches = matches[:limit]
	}
	out := make([]string, len(matches))
	for i, m := range matches {
		out[i] = m.path
	}
	return out
}

// scoreFilePath ranks lower-is-better match quality for workspace @ mentions.
func scoreFilePath(relPath, queryLower string) (int, bool) {
	lower := strings.ToLower(relPath)
	base := lower
	if idx := strings.LastIndexByte(lower, '/'); idx >= 0 {
		base = lower[idx+1:]
	}
	switch {
	case base == queryLower || lower == queryLower:
		return 0, true
	case strings.HasPrefix(base, queryLower):
		return 10, true
	case strings.HasPrefix(lower, queryLower):
		return 20, true
	case strings.Contains(base, queryLower):
		return 30, true
	case strings.Contains(lower, queryLower):
		return 40, true
	}

	// Subsequence match across the path so queries like "acpp" match "acp-projection.ts".
	qi := 0
	gaps := 0
	lastMatch := -1
	for i := 0; i < len(lower) && qi < len(queryLower); i++ {
		if lower[i] == queryLower[qi] {
			if lastMatch >= 0 && i > lastMatch+1 {
				gaps++
			}
			lastMatch = i
			qi++
		}
	}
	if qi == len(queryLower) {
		return 60 + gaps, true
	}
	return 0, false
}
