package acpbridge

import (
	"bufio"
	"bytes"
	"encoding/base64"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"net/http"
	"os"
	"path/filepath"
	"strings"
)

const (
	maxAgyRecoveredMediaBytes        = maxMarkdownImage
	maxAgyRecoveredSessionMediaBytes = 32 << 20
)

type agyUserMedia struct {
	Text   string
	Images []jsontext.Value
}

type agyTranscriptUserRow struct {
	Type    string `json:"type"`
	Content string `json:"content"`
	Media   []struct {
		MimeType string `json:"mime_type"`
		URI      string `json:"uri"`
	} `json:"media"`
}

func unwrapAgyUserRequest(content string) string {
	const openTag = "<USER_REQUEST>"
	const closeTag = "</USER_REQUEST>"
	body := content
	if start := strings.Index(body, openTag); start >= 0 {
		body = body[start+len(openTag):]
	}
	if end := strings.Index(body, closeTag); end >= 0 {
		body = body[:end]
	}
	return strings.TrimSpace(body)
}

func readAgyUserMedia(cfg AgentConfig, sessionID string) []agyUserMedia {
	path, ok := resolveAgyTranscriptPath(cfg, sessionID)
	if !ok {
		return nil
	}
	dataDir, ok := resolveAgyDataDir(cfg)
	if !ok {
		return nil
	}
	sessionRoot := filepath.Join(dataDir, "brain", sessionID)
	return readAgyUserMediaFromFile(path, sessionRoot)
}

func readAgyUserMediaFromFile(transcriptPath, sessionRoot string) []agyUserMedia {
	f, err := os.Open(transcriptPath)
	if err != nil {
		return nil
	}
	defer func() { _ = f.Close() }()

	rootAbs, err := filepath.Abs(sessionRoot)
	if err != nil {
		return nil
	}
	if resolved, err := filepath.EvalSymlinks(rootAbs); err == nil {
		rootAbs = resolved
	}

	r := bufio.NewReaderSize(f, 64<<10)
	var out []agyUserMedia
	totalBytes := 0
	for {
		line, readErr := r.ReadBytes('\n')
		if len(line) > 0 {
			trimmed := bytes.TrimSpace(line)
			if len(trimmed) > 0 && bytes.Contains(trimmed, []byte(`"USER_INPUT"`)) && bytes.Contains(trimmed, []byte(`"media"`)) {
				var row agyTranscriptUserRow
				if json.Unmarshal(trimmed, &row) == nil && row.Type == "USER_INPUT" && len(row.Media) > 0 {
					var images []jsontext.Value
					for _, m := range row.Media {
						if totalBytes >= maxAgyRecoveredSessionMediaBytes {
							break
						}
						img, n := loadAgyUploadedImage(rootAbs, m.URI, m.MimeType, maxAgyRecoveredSessionMediaBytes-totalBytes)
						if len(img) > 0 {
							images = append(images, img)
							totalBytes += n
						}
					}
					if len(images) > 0 {
						out = append(out, agyUserMedia{
							Text:   unwrapAgyUserRequest(row.Content),
							Images: images,
						})
					}
				}
			}
		}
		if readErr != nil {
			break
		}
	}
	return out
}

func loadAgyUploadedImage(sessionRoot, uri, mimeType string, remainingBudget int) (jsontext.Value, int) {
	path := localImagePath(uri)
	if path == "" || !filepath.IsAbs(path) {
		return nil, 0
	}
	resolved, err := filepath.EvalSymlinks(path)
	if err != nil {
		return nil, 0
	}
	rel, err := filepath.Rel(sessionRoot, resolved)
	if err != nil || !filepath.IsLocal(rel) {
		return nil, 0
	}
	info, err := os.Stat(resolved)
	if err != nil || !info.Mode().IsRegular() || info.Size() <= 0 {
		return nil, 0
	}
	limit := min(maxAgyRecoveredMediaBytes, remainingBudget)
	if info.Size() > int64(limit) {
		return nil, 0
	}
	raw, err := os.ReadFile(resolved)
	if err != nil || len(raw) == 0 || len(raw) > limit {
		return nil, 0
	}
	mt := strings.TrimSpace(mimeType)
	if mt == "" || !strings.HasPrefix(mt, "image/") {
		mt = http.DetectContentType(raw)
	}
	if !strings.HasPrefix(mt, "image/") {
		return nil, 0
	}
	encoded, err := json.Marshal(map[string]string{
		"mimeType": mt,
		"data":     base64.StdEncoding.EncodeToString(raw),
	})
	if err != nil {
		return nil, 0
	}
	return jsontext.Value(encoded), len(raw)
}

func mergeAgyUserMediaIntoTranscript(staging *sessionTranscript, entries []agyUserMedia) {
	if staging == nil || len(entries) == 0 {
		return
	}
	cursor := 0
	for _, entry := range entries {
		if len(entry.Images) == 0 {
			continue
		}
		want := strings.TrimSpace(entry.Text)
		matched := -1
		for i := cursor; i < len(staging.items); i++ {
			it := &staging.items[i]
			if it.Kind != "user" || len(it.Images) > 0 {
				continue
			}
			got := strings.TrimSpace(it.Text)
			if want == "" && got == "" || (want != "" && (got == want || strings.HasPrefix(got, want) || strings.HasPrefix(want, got))) {
				matched = i
				break
			}
		}
		if matched >= 0 {
			staging.items[matched].Images = append(staging.items[matched].Images, entry.Images...)
			cursor = matched + 1
		}
	}
}
