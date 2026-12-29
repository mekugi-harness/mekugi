package acpbridge

import (
	"bytes"
	"cmp"
	"context"
	json "encoding/json/v2"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/yuin/goldmark/v2/ast"
	"github.com/yuin/goldmark/v2/parser"
)

const maxMarkdownImage = 20 << 20

func (b *Bridge) ServeMarkdownImage(w http.ResponseWriter, r *http.Request) {
	r.Body = http.MaxBytesReader(w, r.Body, 64<<10)
	if r.ParseForm() != nil {
		http.Error(w, "Invalid image request.", http.StatusBadRequest)
		return
	}
	key := sessionKey{agentID: r.PostForm.Get("agentId"), sessionID: r.PostForm.Get("sessionId")}
	path := localImagePath(r.PostForm.Get("path"))
	if path == "" {
		http.NotFound(w, r)
		return
	}
	cfg, cwd, messages := b.imageMessages(key)
	if !mentionsImage(messages, path) {
		http.NotFound(w, r)
		return
	}
	if cfg.Kind == "gemini" && strings.HasPrefix(path, "gemini-video/") {
		if !b.serveGeminiVideo(w, r, key, path) {
			http.NotFound(w, r)
		}
		return
	}
	if !serveLocalImage(w, imageRoot(cfg, key.sessionID, cwd, path), path) {
		http.NotFound(w, r)
	}
}

func (b *Bridge) serveGeminiVideo(w http.ResponseWriter, r *http.Request, key sessionKey, path string) bool {
	ctx, cancel := context.WithTimeout(r.Context(), 35*time.Second)
	defer cancel()
	proc, err := b.agents[key.agentID].ensureProcess(ctx, true)
	if err != nil {
		return false
	}
	params, err := json.Marshal(map[string]string{"sessionId": key.sessionID, "path": path})
	if err != nil {
		return false
	}
	reply, err := proc.call(ctx, "session/video", params)
	var video struct {
		Data []byte `json:"data"`
	}
	if err != nil || reply.Error != nil || json.Unmarshal(reply.Result, &video) != nil ||
		len(video.Data) > maxMarkdownImage || http.DetectContentType(video.Data) != "video/mp4" {
		return false
	}
	return writeMarkdownMedia(w, video.Data)
}

func imageRoot(cfg AgentConfig, sessionID, cwd, path string) string {
	if cfg.Kind != "agy" || !filepath.IsAbs(path) {
		return cwd
	}
	dir, ok := resolveAgyDataDir(cfg)
	if !ok {
		return cwd
	}
	brain := filepath.Join(dir, "brain")
	rel, err := filepath.Rel(brain, path)
	if err != nil || !filepath.IsLocal(rel) {
		return cwd
	}
	// Never fall back to a broader workspace for another conversation.
	if !filepath.IsLocal(sessionID) || filepath.Base(sessionID) != sessionID || sessionID == "." {
		return ""
	}
	root := filepath.Join(brain, sessionID)
	if info, err := os.Lstat(root); err != nil || !info.IsDir() {
		return ""
	}
	return root
}

// Snapshot immutable strings only. Live and replay item IDs can differ;
// match the published destination rather than trusting a client item ID.
func (b *Bridge) imageMessages(key sessionKey) (AgentConfig, string, []string) {
	b.mu.Lock()
	agent, sess := b.agents[key.agentID], b.sessions[key]
	if agent == nil || sess == nil {
		b.mu.Unlock()
		return AgentConfig{}, "", nil
	}
	cfg, cwd := agent.cfg, sess.cwd
	var messages []string
	for i := range sess.items {
		item := &sess.items[i]
		if item.Text != "" {
			messages = append(messages, item.Text)
		} else if item.toolMessage != "" && (item.Status != "failed" || len(item.MekugiItems) != 0) {
			messages = append(messages, item.toolMessage)
		}
	}
	b.mu.Unlock()
	return cfg, cwd, messages
}

// Async messages survive a subsequent error in the same cell.
func receiptEffects(raw []byte) (string, string) {
	var items []struct {
		To       string `json:"to"`
		Type     string `json:"type"`
		Delivery string `json:"delivery"`
		Text     string `json:"text"`
	}
	if json.Unmarshal(raw, &items) != nil {
		return "", ""
	}
	var messages []string
	var cwd string
	for _, item := range items {
		if item.Type == "projectSwitch" {
			cwd = item.To
		}
		if item.Type == "agentMessage" && item.Delivery == "async" && item.Text != "" {
			messages = append(messages, item.Text)
		}
	}
	return strings.Join(messages, "\n\n"), cwd
}

// Match extractMcpEnvelope and detectMcpMeta in the ACP projection. Resolve
// once on tool input changes, not for every image in a replayed transcript.
func asyncToolMessage(item *sessionItem) string {
	const tool = "send_message_to_user_async"
	title := strings.TrimSpace(cmp.Or(item.Title, item.Name))
	fromTitle := strings.EqualFold(title, "MCP Tool "+tool)
	if !fromTitle && !bytes.Contains(item.RawInput, []byte(tool)) {
		return ""
	}
	type args struct {
		Message string `json:"message"`
	}
	var input struct {
		ToolName  string `json:"toolName,case:ignore"`
		Tool      string `json:"tool"`
		Arguments *args  `json:"arguments,case:ignore"`
		Args      *args  `json:"args"`
		Message   string `json:"message"`
	}
	if json.Unmarshal(item.RawInput, &input) != nil {
		return ""
	}
	if name := cmp.Or(input.ToolName, input.Tool); name != tool && (name != "" || !fromTitle) {
		return ""
	}
	if selected := cmp.Or(input.Arguments, input.Args); selected != nil {
		return selected.Message
	}
	return input.Message
}

func localImagePath(source string) string {
	u, err := url.Parse(source)
	if err != nil || u.Host != "" || u.User != nil || u.Opaque != "" || (u.Scheme != "" && u.Scheme != "file") {
		return ""
	}
	return u.Path
}

func mentionsImage(messages []string, path string) bool {
	for _, message := range messages {
		if !strings.Contains(message, "[") || (!strings.Contains(message, filepath.Base(path)) && !strings.Contains(message, "%")) {
			continue
		}
		source := []byte(message)
		found := false
		_ = ast.Walk(parser.New().Parse(source), func(n ast.Node, entering bool) (ast.WalkStatus, error) {
			if entering {
				switch node := n.(type) {
				case *ast.Image:
					found = localImagePath(string(node.Destination.Value(source))) == path
				case *ast.Link:
					found = localImagePath(string(node.Destination.Value(source))) == path
				}
			}
			if found {
				return ast.WalkStop, nil
			}
			return ast.WalkContinue, nil
		})
		if found {
			return true
		}
	}
	return false
}

func serveLocalImage(w http.ResponseWriter, dir, path string) bool {
	if !filepath.IsAbs(dir) {
		return false
	}
	if filepath.IsAbs(path) {
		rel, err := filepath.Rel(dir, path)
		if err != nil {
			return false
		}
		path = rel
	}
	if !filepath.IsLocal(path) {
		return false
	}
	root, err := os.OpenRoot(dir)
	if err != nil {
		return false
	}
	defer root.Close()
	info, err := root.Stat(path)
	if err != nil || !info.Mode().IsRegular() || info.Size() > maxMarkdownImage {
		return false
	}
	f, err := root.Open(path)
	if err != nil {
		return false
	}
	defer f.Close()
	data, err := io.ReadAll(io.LimitReader(f, maxMarkdownImage+1))
	if err != nil || len(data) > maxMarkdownImage {
		return false
	}
	return writeMarkdownMedia(w, data)
}

func writeMarkdownMedia(w http.ResponseWriter, data []byte) bool {
	switch mime := http.DetectContentType(data); mime {
	case "image/png", "image/jpeg", "image/gif", "image/webp", "video/mp4", "video/webm":
		w.Header().Set("Content-Type", mime)
		w.Header().Set("X-Content-Type-Options", "nosniff")
		_, _ = w.Write(data)
		return true
	}
	return false
}
