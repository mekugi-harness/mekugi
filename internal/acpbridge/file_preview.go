package acpbridge

import (
	"bytes"
	json "encoding/json/v2"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"unicode/utf8"
)

const detailFileLimit = 8 << 20

func (b *Bridge) ServeFile(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	r.Body = http.MaxBytesReader(w, r.Body, 512<<10)
	if r.ParseForm() != nil {
		http.Error(w, "Invalid file request.", http.StatusBadRequest)
		return
	}
	form := r.PostForm
	key := sessionKey{agentID: form.Get("agentId"), sessionID: form.Get("sessionId")}
	b.mu.Lock()
	agent, sess := b.agents[key.agentID], b.sessions[key]
	if agent == nil || sess == nil {
		b.mu.Unlock()
		http.Error(w, "Session unavailable.", http.StatusNotFound)
		return
	}
	cfg, cwd := agent.cfg, sess.cwd
	b.mu.Unlock()
	open := func(path string) *os.File {
		return openLocalResource(resourceRoot(cfg, key.sessionID, cwd, path), path, 0)
	}
	if paths := form["paths"]; len(paths) > 0 {
		if len(paths) > 32 || form.Has("path") {
			http.Error(w, "Invalid file request.", http.StatusBadRequest)
			return
		}
		var found []string
		for _, path := range paths {
			if f := open(path); f != nil {
				f.Close()
				found = append(found, path)
			}
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.MarshalWrite(w, map[string][]string{"paths": found})
		return
	}
	f := open(form.Get("path"))
	if f == nil {
		http.Error(w, "The requested file is unavailable.", http.StatusNotFound)
		return
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, detailFileLimit+1))
	if err != nil || len(data) > detailFileLimit || !utf8.Valid(data) || bytes.IndexByte(data, 0) >= 0 {
		http.Error(w, "Preview requires a UTF-8 text file up to 8 MiB.", http.StatusUnprocessableEntity)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.MarshalWrite(w, map[string]string{"text": string(data)})
}

func openLocalResource(dir, path string, limit int64) *os.File {
	if !filepath.IsAbs(dir) {
		return nil
	}
	if filepath.IsAbs(path) {
		rel, err := filepath.Rel(dir, path)
		if err != nil {
			return nil
		}
		path = rel
	}
	if !filepath.IsLocal(path) {
		return nil
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return nil
	}
	defer root.Close()
	info, err := root.Stat(path)
	if err != nil || !info.Mode().IsRegular() || (limit > 0 && info.Size() > limit) {
		return nil
	}
	f, err := root.Open(path)
	if err != nil {
		return nil
	}
	return f
}
