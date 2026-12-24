package main

import (
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"net/url"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"unicode"

	"github.com/yuin/goldmark/v2/ast"
	"github.com/yuin/goldmark/v2/parser"
	"github.com/yuin/goldmark/v2/text"
	"github.com/yuin/goldmark/v2/util"
	htmlParser "golang.org/x/net/html"
)

type markdownDocument struct {
	anchors   map[string]bool
	links     []string
	codeSpans []string
	hasEmDash bool
}

var personalHostPathPattern = regexp.MustCompile(`/(?:home|Users)/([A-Za-z0-9._-]+)/`)

var placeholderHostUsers = map[string]bool{
	"alice":   true,
	"bob":     true,
	"dev":     true,
	"example": true,
	"user":    true,
}

var checkedRepoPathPrefixes = []string{
	"internal/",
	"mekugi-tui/",
	"mekugi-webui/",
	"codex-rs/",
	"docs/",
	"formal/",
	"scripts/",
	"modules/",
}

func checkDocs(root string) error {
	paths, err := documentationPaths(root)
	if err != nil {
		return err
	}
	retiredPhrases, err := loadRetiredDocPhrases(root)
	if err != nil {
		return err
	}

	cache := make(map[string]markdownDocument)
	rawCache := make(map[string][]byte)
	read := func(path string) (markdownDocument, []byte, error) {
		path = filepath.Clean(path)
		if document, ok := cache[path]; ok {
			return document, rawCache[path], nil
		}
		data, err := os.ReadFile(path)
		if err != nil {
			return markdownDocument{}, nil, err
		}
		document := parseMarkdown(data)
		cache[path] = document
		rawCache[path] = data
		return document, data, nil
	}
	var failures []error
	for _, path := range paths {
		document, data, err := read(path)
		if err != nil {
			return err
		}
		for _, destination := range document.links {
			link, err := url.Parse(destination)
			if err != nil {
				failures = append(failures, fmt.Errorf("%s: invalid link %q: %w", path, destination, err))
				continue
			}
			if link.Scheme != "" || link.Host != "" {
				continue
			}
			target := path
			if link.Path != "" {
				if strings.HasPrefix(link.Path, "/") {
					target = filepath.Join(root, filepath.FromSlash(strings.TrimPrefix(link.Path, "/")))
				} else {
					target = filepath.Join(filepath.Dir(path), filepath.FromSlash(link.Path))
				}
			}
			if _, err := os.Stat(target); err != nil {
				failures = append(failures, fmt.Errorf("%s: link %q: %w", path, destination, err))
				continue
			}
			if link.Fragment == "" || (filepath.Ext(target) != ".md" && filepath.Ext(target) != ".mdx") {
				continue
			}
			targetDocument, _, err := read(target)
			if err != nil {
				failures = append(failures, fmt.Errorf("%s: link %q: %w", path, destination, err))
				continue
			}
			if !targetDocument.anchors[link.Fragment] {
				failures = append(failures, fmt.Errorf("%s: missing heading anchor %q", path, destination))
			}
		}

		rel, relErr := filepath.Rel(root, path)
		if relErr == nil {
			rel = filepath.ToSlash(rel)
			if isMekugiOwnedDoc(rel) {
				failures = append(failures, checkMekugiDocQuality(root, rel, path, data, document, retiredPhrases)...)
			}
		}
	}
	if err := errors.Join(failures...); err != nil {
		return err
	}
	fmt.Printf("Checked local links, heading anchors, and doc guards in %d documents.\n", len(paths))
	return nil
}

func isMekugiOwnedDoc(rel string) bool {
	if filepath.Ext(rel) != ".md" && filepath.Ext(rel) != ".mdx" {
		return false
	}
	switch rel {
	case "README.md", "CONTRIBUTING.md", "MEKUGI_CHANGELOG.md":
		return true
	}
	return strings.HasPrefix(rel, "docs/")
}

func isActiveUserGuide(rel string) bool {
	return rel == "README.md" || rel == "docs/product.md" || strings.HasPrefix(rel, "docs/guide/")
}

func isHistoricalDoc(rel string) bool {
	return strings.HasPrefix(rel, "docs/testing/") ||
		strings.HasPrefix(rel, "docs/verification/") ||
		strings.HasPrefix(rel, "docs/adr/") ||
		rel == "docs/codex-router-e2e.md"
}

func checkMekugiDocQuality(
	root, rel, path string,
	data []byte,
	document markdownDocument,
	retiredPhrases []string,
) []error {
	var failures []error
	if document.hasEmDash {
		failures = append(failures, fmt.Errorf("%s: em dash (\u2014) is disallowed in Mekugi documentation", path))
	}
	for _, match := range personalHostPathPattern.FindAllSubmatch(data, -1) {
		if len(match) < 2 || placeholderHostUsers[strings.ToLower(string(match[1]))] {
			continue
		}
		failures = append(failures, fmt.Errorf("%s: host-specific personal path %q is disallowed", path, string(match[0])))
		break
	}
	if !isHistoricalDoc(rel) {
		for _, span := range document.codeSpans {
			target, ok := checkedRepoPathFromCodeSpan(span)
			if !ok {
				continue
			}
			if _, err := os.Stat(filepath.Join(root, filepath.FromSlash(target))); err != nil {
				failures = append(failures, fmt.Errorf("%s: missing repository path in code span %q", path, span))
			}
		}
	}
	if isActiveUserGuide(rel) && len(retiredPhrases) > 0 {
		lower := strings.ToLower(string(data))
		for _, phrase := range retiredPhrases {
			if strings.Contains(lower, strings.ToLower(phrase)) {
				failures = append(failures, fmt.Errorf("%s: retired phrase %q is disallowed in active guides", path, phrase))
			}
		}
	}
	return failures
}

func checkedRepoPathFromCodeSpan(span string) (string, bool) {
	span = strings.TrimSpace(span)
	if span == "" || strings.ContainsAny(span, " \t\n*?{}<>$,;=()[]\"'") || strings.Contains(span, "...") || strings.Contains(span, "::") {
		return "", false
	}
	matched := false
	for _, prefix := range checkedRepoPathPrefixes {
		if strings.HasPrefix(span, prefix) {
			matched = true
			break
		}
	}
	if !matched {
		return "", false
	}
	cleaned := span
	if before, _, found := strings.Cut(cleaned, "#"); found {
		cleaned = before
	}
	if idx := strings.LastIndex(cleaned, ":"); idx > 0 {
		suffix := cleaned[idx+1:]
		if suffix != "" && strings.Trim(suffix, "0123456789-") == "" {
			cleaned = cleaned[:idx]
		}
	}
	cleaned = strings.TrimSuffix(cleaned, "/")
	if cleaned == "" {
		return "", false
	}
	for segment := range strings.SplitSeq(cleaned, "/") {
		switch segment {
		case "node_modules", "dist", "target", "__pycache__", ".worktrees":
			return "", false
		}
	}
	return cleaned, true
}

func loadRetiredDocPhrases(root string) ([]string, error) {
	policyPath := filepath.Join(root, "scripts", "pruned-surfaces.toml")
	data, err := os.ReadFile(policyPath)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", policyPath, err)
	}
	var phrases []string
	inDocs := false
	inArray := false
	for line := range strings.SplitSeq(string(data), "\n") {
		trimmed := strings.TrimSpace(line)
		if trimmed == "" || strings.HasPrefix(trimmed, "#") {
			continue
		}
		if strings.HasPrefix(trimmed, "[") && !inArray {
			inDocs = trimmed == "[docs]"
			continue
		}
		if !inDocs {
			continue
		}
		if !inArray {
			if rest, ok := strings.CutPrefix(trimmed, "retired_phrases"); ok {
				rest = strings.TrimSpace(rest)
				if rest, ok = strings.CutPrefix(rest, "="); ok {
					trimmed = strings.TrimSpace(rest)
					if rest, ok = strings.CutPrefix(trimmed, "["); ok {
						inArray = true
						trimmed = rest
					}
				}
			} else {
				continue
			}
		}
		if inArray {
			if before, _, closed := strings.Cut(trimmed, "]"); closed {
				trimmed = before
				inArray = false
			}
			for part := range strings.SplitSeq(trimmed, ",") {
				item := strings.TrimSpace(part)
				if item == "" || strings.HasPrefix(item, "#") {
					continue
				}
				if unquoted, err := strconv.Unquote(item); err == nil && unquoted != "" {
					phrases = append(phrases, unquoted)
				}
			}
		}
	}
	return phrases, nil
}

func documentationPaths(root string) ([]string, error) {
	var paths []string
	if _, err := os.Stat(filepath.Join(root, ".git")); err == nil {
		// Include tracked files even when ignored, and exclude ignored local scratch.
		data, err := exec.Command("git", "-C", root, "ls-files", "--cached", "--others", "--exclude-standard", "-z").Output()
		if err != nil {
			return nil, fmt.Errorf("list documentation: %w", err)
		}
		for name := range strings.SplitSeq(string(data), "\x00") {
			if documentPath(name) {
				path := filepath.Join(root, name)
				if _, err := os.Lstat(path); errors.Is(err, os.ErrNotExist) {
					continue
				} else if err != nil {
					return nil, err
				}
				paths = append(paths, path)
			}
		}
		return paths, nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, err
	}
	// The commit hook supplies a checkout of the index without repository metadata.
	err := filepath.WalkDir(root, func(path string, entry fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if entry.IsDir() {
			if excludedDocDirectory(entry.Name()) {
				return filepath.SkipDir
			}
		} else if documentPath(path) {
			paths = append(paths, path)
		}
		return nil
	})
	return paths, err
}

func documentPath(path string) bool {
	for part := range strings.SplitSeq(filepath.ToSlash(path), "/") {
		if excludedDocDirectory(part) {
			return false
		}
	}
	switch filepath.Ext(path) {
	case ".md", ".mdx", ".rst", ".adoc", ".txt":
		return true
	}
	return false
}

func excludedDocDirectory(name string) bool {
	switch name {
	case ".git", ".worktrees", "graphify-out", "node_modules", "vendor", "testdata", "dist", "build":
		return true
	}
	return false
}

func parseMarkdown(source []byte) markdownDocument {
	document := markdownDocument{anchors: make(map[string]bool)}
	// Custom anchors do not participate in automatic heading numbering.
	headingIDs := make(map[string]bool)
	root := parser.New().Parse(source)
	// Goldmark escapes URLs for HTML attributes; the link checker needs the URL itself.
	recordLink := func(destination text.SingleLineValue) {
		escaped := util.URLEscape([]byte(destination.Value(source)))
		document.links = append(document.links, strings.ReplaceAll(string(escaped), "&amp;", "&"))
	}
	var title strings.Builder
	_ = ast.Walk(root, func(node ast.Node, entering bool) (ast.WalkStatus, error) {
		if !entering {
			return ast.WalkContinue, nil
		}
		switch node := node.(type) {
		case *ast.CodeBlock:
			return ast.WalkSkipChildren, nil
		case *ast.Text:
			if strings.ContainsRune(node.Value.Value(source), '\u2014') {
				document.hasEmDash = true
			}
		case *ast.CodeSpan:
			value := node.Value.Value(source)
			document.codeSpans = append(document.codeSpans, value)
		case *ast.Link:
			recordLink(node.Destination)
		case *ast.Image:
			recordLink(node.Destination)
		case *ast.RawHTML:
			recordHTMLAnchors(node.Value.Bytes(source), document.anchors)
		case *ast.HTMLBlock:
			recordHTMLAnchors(node.Value.Bytes(source), document.anchors)
		case *ast.Heading:
			title.Reset()
			_ = ast.Walk(node, func(child ast.Node, entering bool) (ast.WalkStatus, error) {
				if entering {
					switch child := child.(type) {
					case *ast.Text:
						title.WriteString(child.Value.Value(source))
						if child.SoftLineBreak() || child.HardLineBreak() {
							title.WriteByte(' ')
						}
					case *ast.CodeSpan:
						title.WriteString(child.Value.Value(source))
					}
				}
				return ast.WalkContinue, nil
			})
			base := strings.Map(func(r rune) rune {
				switch {
				case r == ' ':
					return '-'
				case unicode.IsLetter(r), unicode.IsNumber(r), unicode.IsMark(r), r == '-', r == '_':
					return unicode.ToLower(r)
				default:
					return -1
				}
			}, title.String())
			anchor := base
			for suffix := 1; headingIDs[anchor]; suffix++ {
				anchor = fmt.Sprintf("%s-%d", base, suffix)
			}
			headingIDs[anchor] = true
			document.anchors[anchor] = true
		}
		return ast.WalkContinue, nil
	})
	return document
}

func recordHTMLAnchors(source []byte, anchors map[string]bool) {
	tokens := htmlParser.NewTokenizer(bytes.NewReader(source))
	for {
		switch tokens.Next() {
		case htmlParser.ErrorToken:
			return
		case htmlParser.StartTagToken, htmlParser.SelfClosingTagToken:
			token := tokens.Token()
			for _, attribute := range token.Attr {
				if attribute.Key == "id" || (token.Data == "a" && attribute.Key == "name") {
					anchors[attribute.Val] = true
				}
			}
		}
	}
}
