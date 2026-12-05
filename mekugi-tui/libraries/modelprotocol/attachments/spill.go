package attachments

import (
	"crypto/rand"
	"encoding/hex"
	json "encoding/json/v2"
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"syscall"
	"unicode"
)

const (
	LargeMessageThreshold = 256
	UserMessagesSubdir    = "user_messages"
	selectionAppendix     = "\n\n---\nUser selections:\n"
)

// FormatPathReference formats path as an @path reference accepted by native context_sources.
func FormatPathReference(path string) string {
	if path != "" && strings.IndexFunc(path, unicode.IsSpace) < 0 &&
		!strings.ContainsAny(path, "'\"`()[]{}<>;,#") &&
		!strings.ContainsRune(".,:!?", rune(path[len(path)-1])) {
		return "@" + path
	}
	if !strings.ContainsRune(path, '\'') {
		return "@'" + path + "'"
	}
	return "@" + strconv.Quote(path)
}

// SpillUserInputs dumps >256-byte user text under $SESSION_TMP/user_messages/
// and replaces it with an @path attachment while keeping existing attachments.
func SpillUserInputs(sessionID string, input []map[string]any) ([]map[string]any, bool, error) {
	if sessionID == "" || sessionID == "." || sessionID == ".." || strings.ContainsAny(sessionID, `/\`) {
		return input, false, nil
	}
	var texts, selections, refs []string
	var kept []map[string]any
	for _, part := range input {
		if part["type"] != "text" {
			kept = append(kept, part)
			continue
		}
		text, _ := part["text"].(string)
		if isQuestionReply(text) {
			return input, false, nil
		}
		switch {
		case strings.HasPrefix(text, "<mekugi-file-attachments-v"):
			kept = append(kept, part)
		case strings.HasPrefix(text, selectionAppendix):
			selections = append(selections, text)
		case strings.HasPrefix(text, "@") && isStandaloneRef(text, part["text_elements"]):
			if !slices.Contains(refs, text) {
				refs = append(refs, text)
			}
		default:
			texts = append(texts, text)
			refs = appendElementRefs(refs, part["text_elements"])
		}
	}
	combined := strings.Join(texts, "\n")
	if len(combined) <= LargeMessageThreshold {
		return input, false, nil
	}
	path, err := writeSpillFile(sessionID, combined+strings.Join(selections, ""))
	if err != nil {
		return input, false, err
	}
	mention := FormatPathReference(path)
	var b strings.Builder
	var elements []map[string]any
	add := func(tok string) {
		if b.Len() > 0 {
			b.WriteByte(' ')
		}
		start := b.Len()
		b.WriteString(tok)
		elements = append(elements, map[string]any{"byteRange": map[string]int{"start": start, "end": b.Len()}, "placeholder": tok})
	}
	add(mention)
	for _, ref := range refs {
		if ref != mention {
			add(ref)
		}
	}
	return append([]map[string]any{{"type": "text", "text": b.String(), "text_elements": elements}}, kept...), true, nil
}

func writeSpillFile(sessionID, payload string) (string, error) {
	sessionTmp := filepath.Join(os.TempDir(), "mekugi-session-"+sessionID)
	dir := filepath.Join(sessionTmp, UserMessagesSubdir)
	for _, d := range []string{sessionTmp, dir} {
		info, err := os.Lstat(d)
		if errors.Is(err, os.ErrNotExist) {
			if mkErr := os.Mkdir(d, 0o700); mkErr != nil && !errors.Is(mkErr, os.ErrExist) {
				return "", mkErr
			}
			info, err = os.Lstat(d)
		}
		if err != nil || !info.IsDir() || info.Mode()&os.ModeSymlink != 0 {
			return "", errors.New("session temp path must be a regular directory")
		}
	}
	for range 4 {
		var buf [4]byte
		_, _ = rand.Read(buf[:])
		path := filepath.Join(dir, "msg-"+hex.EncodeToString(buf[:]))
		f, err := os.OpenFile(path, os.O_WRONLY|os.O_CREATE|os.O_EXCL|syscall.O_NOFOLLOW, 0o600)
		if errors.Is(err, os.ErrExist) {
			continue
		}
		if err != nil {
			return "", err
		}
		_, wErr := f.WriteString(payload)
		if err := errors.Join(wErr, f.Close()); err != nil {
			_ = os.Remove(path)
			return "", err
		}
		return path, nil
	}
	return "", errors.New("could not allocate unique user message spill path")
}

func isStandaloneRef(text string, rawElements any) bool {
	if rawElements != nil {
		if data, err := json.Marshal(rawElements); err != nil || (string(data) != "null" && string(data) != "[]") {
			return false
		}
	}
	_, err := ParseReference(text)
	return err == nil
}

func isQuestionReply(text string) bool {
	s := strings.TrimSpace(text)
	if strings.HasPrefix(s, "# Context from my IDE setup:\n") {
		if _, req, ok := strings.CutLast(s, "\n## My request for Codex:\n"); ok {
			s = strings.TrimSpace(req)
		}
	}
	return strings.HasPrefix(s, "<question_answers>") && strings.Contains(s, "</question_answers>")
}

func appendElementRefs(dst []string, raw any) []string {
	if raw == nil {
		return dst
	}
	data, err := json.Marshal(raw)
	if err != nil {
		return dst
	}
	var els []struct {
		Placeholder string `json:"placeholder"`
	}
	if json.Unmarshal(data, &els) != nil {
		return dst
	}
	for _, el := range els {
		if (strings.HasPrefix(el.Placeholder, "@") || strings.HasPrefix(el.Placeholder, "$")) && !slices.Contains(dst, el.Placeholder) {
			dst = append(dst, el.Placeholder)
		}
	}
	return dst
}
