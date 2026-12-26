package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"net/http"
	"os"
	"regexp"
	"time"
)

const (
	figureUpstreamTimeout = 5 * time.Second
	maxFigureBytes        = 8 << 20
)

var figureIDPattern = regexp.MustCompile(`^[A-Za-z0-9_-]{4,64}$`)

// ServeFigure serves a validated Mekugi figure JSON payload from the local
// FigureDir or, on miss, from the optional configured FigureUpstreamURL.
func (b *Bridge) ServeFigure(w http.ResponseWriter, r *http.Request, figureID string) {
	if !figureIDPattern.MatchString(figureID) {
		http.Error(w, "Invalid figure ID.", http.StatusBadRequest)
		return
	}

	if data, ok := b.readLocalFigure(figureID); ok {
		writeFigureJSON(w, data)
		return
	}

	if b.figureUpstreamURL != "" {
		if data, ok := b.fetchUpstreamFigure(r.Context(), figureID); ok {
			writeFigureJSON(w, data)
			return
		}
	}

	http.NotFound(w, r)
}

func (b *Bridge) readLocalFigure(figureID string) ([]byte, bool) {
	if b.figureDir == "" {
		return nil, false
	}
	root, err := os.OpenRoot(b.figureDir)
	if err != nil {
		return nil, false
	}
	defer root.Close()

	f, err := root.Open(figureID + ".json")
	if err != nil {
		return nil, false
	}
	defer f.Close()

	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxFigureBytes {
		return nil, false
	}
	data, err := io.ReadAll(io.LimitReader(f, maxFigureBytes+1))
	if err != nil || len(data) == 0 || len(data) > maxFigureBytes || !jsontext.Value(data).IsValid() {
		return nil, false
	}
	return data, true
}

func (b *Bridge) fetchUpstreamFigure(parent context.Context, figureID string) ([]byte, bool) {
	ctx, cancel := context.WithTimeout(parent, figureUpstreamTimeout)
	defer cancel()

	base := b.codeModeMCPBaseURL()
	if base == "" {
		return nil, false
	}
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, base+"/figures/"+figureID, nil)
	if err != nil {
		return nil, false
	}
	if b.figureUpstreamToken != "" {
		req.Header.Set("Authorization", "Bearer "+b.figureUpstreamToken)
	}
	resp, err := b.httpClient.Do(req)
	if err != nil {
		return nil, false
	}
	defer resp.Body.Close()

	if resp.StatusCode != http.StatusOK {
		_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
		return nil, false
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxFigureBytes+1))
	if err != nil || len(data) == 0 || len(data) > maxFigureBytes || !jsontext.Value(data).IsValid() {
		return nil, false
	}
	return data, true
}

func writeFigureJSON(w http.ResponseWriter, data []byte) {
	// Remote Devboxes still emit the rich figure schema under its former
	// version number. Normalize only the ACP envelope, not the stored artifact
	// or the unversioned report blocks. The UI still validates every field.
	var envelope map[string]jsontext.Value
	if json.Unmarshal(data, &envelope) == nil && string(envelope["version"]) == "2" {
		envelope["version"] = jsontext.Value("1")
		if normalized, err := json.Marshal(envelope, json.Deterministic(true)); err == nil {
			data = normalized
		}
	}
	w.Header().Set("Content-Type", "application/json")
	w.Header().Set("Cache-Control", "private, max-age=60")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	w.WriteHeader(http.StatusOK)
	_, _ = w.Write(data)
}
