package acpbridge

import (
	"bytes"
	"context"
	"encoding/binary"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"syscall"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

var (
	errAgyStopped   = errors.New("AGY server is not running")
	errAgyServer    = errors.New("AGY server unavailable. Check agy server status on the connector machine.")
	errAgyStart     = errors.New("Could not start AGY. Check the CLI installation and run agy login on the connector machine.")
	errAgyDictation = errors.New("AGY dictation failed. Check account access and try again.")
)

type agyDaemon struct {
	Schema   int    `json:"schemaVersion"`
	Protocol int    `json:"protocolVersion"`
	PID      int    `json:"pid"`
	Port     int    `json:"port"`
	CSRF     string `json:"csrfToken"`
}

// Use the shared CLI server for the same default AGY account, never a URL
// or credential supplied by the browser. Custom data roots are separate accounts.
func (b *Bridge) dictationServer(ctx context.Context, id string, starting func() error) (agyDaemon, error) {
	agent := b.agents[id]
	if agent == nil || agent.cfg.Kind != "agy" || filepath.Base(agent.cfg.Command) != "agy" {
		return agyDaemon{}, errors.New("Dictation requires an Antigravity CLI agent.")
	}
	home, err := os.UserHomeDir()
	if err != nil {
		return agyDaemon{}, errAgyServer
	}
	if !usesDefaultAgyAccountDir(agent.cfg.Args, home) {
		return agyDaemon{}, errors.New("Dictation requires the default AGY account directory.")
	}
	path := filepath.Join(home, ".gemini", "antigravity-cli", "daemon", "cli-server.json")
	server, err := readAgyDaemon(path)
	if !errors.Is(err, errAgyStopped) {
		return server, err
	}

	// Only start a missing or dead daemon. Never restart a shared server or
	// pass ACP arguments, browser input or command output across this boundary.
	if err := starting(); err != nil {
		return agyDaemon{}, err
	}
	startCtx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	if exec.CommandContext(startCtx, agent.cfg.Command, "server", "start").Run() != nil {
		return agyDaemon{}, errAgyStart
	}
	server, err = readAgyDaemon(path)
	if errors.Is(err, errAgyStopped) {
		return agyDaemon{}, errAgyStart
	}
	return server, err
}

func usesDefaultAgyAccountDir(args []string, home string) bool {
	geminiDir := ".gemini"
	appDataDir := "antigravity-cli"
	hasCustomFlag := false
	for i := 0; i < len(args); i++ {
		arg := args[i]
		if !strings.HasPrefix(arg, "-") {
			continue
		}
		rawFlag, val, hasEq := strings.Cut(arg, "=")
		name := strings.TrimLeft(strings.ReplaceAll(rawFlag, "_", "-"), "-")
		switch name {
		case "cli-dir-name":
			if !hasEq {
				if i+1 >= len(args) {
					return false
				}
				i++
				val = args[i]
			}
			if val != "" {
				return false
			}
		case "gemini-dir":
			if !hasEq {
				if i+1 >= len(args) {
					return false
				}
				i++
				val = args[i]
			}
			if val == "" {
				return false
			}
			geminiDir = val
			hasCustomFlag = true
		case "app-data-dir":
			if !hasEq {
				if i+1 >= len(args) {
					return false
				}
				i++
				val = args[i]
			}
			if val == "" {
				return false
			}
			appDataDir = val
			hasCustomFlag = true
		}
	}
	if !hasCustomFlag {
		return true
	}
	base := geminiDir
	if !filepath.IsAbs(base) {
		base = filepath.Join(home, base)
	}
	base = filepath.Clean(base)
	resolved := filepath.Join(base, appDataDir)
	if filepath.IsAbs(appDataDir) {
		resolved = filepath.Clean(appDataDir)
	}
	defaultDir := filepath.Clean(filepath.Join(home, ".gemini", "antigravity-cli"))
	if resolved == defaultDir {
		return true
	}
	if defaultInfo, err := os.Stat(defaultDir); err == nil {
		if resolvedInfo, err := os.Stat(resolved); err == nil && os.SameFile(defaultInfo, resolvedInfo) {
			return true
		}
	}
	if target, err := os.Readlink(resolved); err == nil {
		if !filepath.IsAbs(target) {
			target = filepath.Join(filepath.Dir(resolved), target)
		}
		if filepath.Clean(target) == defaultDir {
			return true
		}
	}
	if base == filepath.Clean(agyGeminiOverlayDir()) && appDataDir == "antigravity-cli" {
		if _, err := os.Lstat(resolved); errors.Is(err, os.ErrNotExist) {
			return true
		}
	}
	return false
}

func readAgyDaemon(path string) (agyDaemon, error) {
	file, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW|syscall.O_NONBLOCK, 0)
	if errors.Is(err, os.ErrNotExist) {
		return agyDaemon{}, errAgyStopped
	}
	if err != nil {
		return agyDaemon{}, errAgyServer
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Mode().Perm()&0077 != 0 || info.Sys().(*syscall.Stat_t).Uid != uint32(os.Geteuid()) {
		return agyDaemon{}, errAgyServer
	}
	var server agyDaemon
	if json.UnmarshalRead(io.LimitReader(file, 64<<10), &server) != nil ||
		server.Schema != 1 || server.Protocol != 1 || server.PID <= 0 ||
		server.Port < 1 || server.Port > 65535 || server.CSRF == "" {
		return agyDaemon{}, errAgyServer
	}
	if err := syscall.Kill(server.PID, 0); err != nil {
		if errors.Is(err, syscall.ESRCH) {
			return agyDaemon{}, errAgyStopped
		}
		return agyDaemon{}, errAgyServer
	}
	return server, nil
}

type agyAudioEvent struct {
	Ready *struct {
		ID string `json:"sessionId"`
	} `json:"ready"`
	Transcription *struct {
		Text  string `json:"text"`
		Final bool   `json:"isFinal"`
	} `json:"transcription"`
	Complete *struct{} `json:"complete"`
	Error    *struct{} `json:"error"`
}

// Connect server streams have a flags byte and big-endian length per
// envelope. HTTP 200 alone does not indicate a successful end of stream.
func nextAudioEvent(r io.Reader) (agyAudioEvent, bool, error) {
	var header [5]byte
	var event agyAudioEvent
	if _, err := io.ReadFull(r, header[:]); err != nil {
		return event, false, errAgyDictation
	}
	size := binary.BigEndian.Uint32(header[1:])
	if size > 256<<10 || (header[0] != 0 && header[0] != 2) {
		return event, false, errAgyDictation
	}
	data := make([]byte, size)
	if _, err := io.ReadFull(r, data); err != nil || json.Unmarshal(data, &event) != nil || event.Error != nil {
		return event, false, errAgyDictation
	}
	return event, header[0] == 2, nil
}

func (d agyDaemon) audioRPC(ctx context.Context, transport *http.Transport, method string, body any) (io.ReadCloser, error) {
	payload, err := json.Marshal(body)
	if err != nil {
		return nil, errAgyDictation
	}
	stream := method == "StreamAudioTranscription"
	contentType := "application/json"
	if stream {
		contentType = "application/connect+json"
		payload = append(binary.BigEndian.AppendUint32([]byte{0}, uint32(len(payload))), payload...)
	}
	endpoint := fmt.Sprintf("http://127.0.0.1:%d/exa.language_server_pb.LanguageServerService/%s", d.Port, method)
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(payload))
	if err != nil {
		return nil, errAgyDictation
	}
	req.Header.Set("Content-Type", contentType)
	req.Header.Set("Connect-Protocol-Version", "1")
	req.Header.Set("X-Codeium-Csrf-Token", d.CSRF)
	res, err := transport.RoundTrip(req)
	if err != nil {
		return nil, errAgyServer
	}
	if res.StatusCode != http.StatusOK {
		res.Body.Close()
		return nil, errAgyDictation
	}
	if stream {
		return res.Body, nil
	}
	defer res.Body.Close()
	var reply struct{}
	if json.UnmarshalRead(io.LimitReader(res.Body, 4096), &reply) != nil {
		return nil, errAgyDictation
	}
	return nil, nil
}

// ServeDictation owns one cancellable AGY audio session, not an ACP turn.
func (b *Bridge) ServeDictation(ctx context.Context, agentID string, conn *websocket.Conn) error {
	server, err := b.dictationServer(ctx, agentID, func() error {
		return controlapi.WriteDictation(ctx, conn, controlapi.DictationEvent{AgyStarting: true})
	})
	if err != nil {
		return err
	}
	ctx, cancel := context.WithTimeout(ctx, 4*time.Minute)
	defer cancel()
	transport := &http.Transport{ResponseHeaderTimeout: 15 * time.Second}
	defer transport.CloseIdleConnections()
	stream, err := server.audioRPC(ctx, transport, "StreamAudioTranscription", struct {
		Mime string `json:"mimeType"`
	}{"audio/pcm;rate=16000"})
	if err != nil {
		return err
	}
	defer stream.Close()
	startup := time.AfterFunc(15*time.Second, cancel)
	first, end, err := nextAudioEvent(stream)
	startup.Stop()
	if err != nil || end || first.Ready == nil || first.Ready.ID == "" {
		return errAgyDictation
	}
	if err := controlapi.WriteDictation(ctx, conn, controlapi.DictationEvent{Ready: true}); err != nil {
		return err
	}
	// Reads and writes must progress independently: the server may revise
	// the draft while a chunk is in flight or while the microphone is quiet.
	sent := make(chan error, 1)
	stopping := make(chan struct{})
	go func() {
		err := server.sendAudio(ctx, transport, first.Ready.ID, conn, stopping)
		sent <- err
		close(sent)
		if err != nil {
			cancel()
		}
	}()
	defer func() { cancel(); <-sent }()
	var draft string
	complete, final := false, false
	for {
		event, end, err := nextAudioEvent(stream)
		if err != nil {
			return err
		}
		if end {
			if !complete || (!final && draft != "") {
				return errAgyDictation
			}
			select {
			case <-stopping:
				if err := <-sent; err != nil {
					return err
				}
			default:
				return errAgyDictation
			}
			return controlapi.WriteDictation(ctx, conn, controlapi.DictationEvent{Text: draft, Done: true})
		}
		if u := event.Transcription; u != nil {
			// AGY sends cumulative drafts, not deltas.
			if len(u.Text) > 64<<10 {
				return errAgyDictation
			}
			final = u.Final
			if draft != u.Text {
				draft = u.Text
				if err := controlapi.WriteDictation(ctx, conn, controlapi.DictationEvent{Text: draft}); err != nil {
					return err
				}
			}
		}
		if event.Complete != nil {
			complete = true
		}
	}
}

func (d agyDaemon) sendAudio(ctx context.Context, transport *http.Transport, id string, conn *websocket.Conn, stopping chan<- struct{}) error {
	var recording controlapi.PCMRecording
	for {
		frame, err := recording.Read(ctx, conn)
		if err != nil {
			return errAgyDictation
		}
		if frame.Stop {
			close(stopping)
			_, err = d.audioRPC(ctx, transport, "EndAudioSession", struct {
				ID   string `json:"sessionId"`
				Last int    `json:"lastSequenceNumber"`
			}{id, recording.Frames - 1})
			return err
		}
		_, err = d.audioRPC(ctx, transport, "SendAudioChunk", struct {
			ID   string `json:"sessionId"`
			Data []byte `json:"data"`
			Seq  int    `json:"sequenceNumber"`
		}{id, frame.Audio, recording.Frames - 1})
		if err != nil {
			return err
		}
	}
}
