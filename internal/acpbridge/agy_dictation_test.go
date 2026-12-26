package acpbridge

import (
	"bytes"
	"context"
	"encoding/binary"
	json "encoding/json/v2"
	"fmt"
	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func testDictation(t *testing.T, pcm []byte, serve func(context.Context, *websocket.Conn) error) []string {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 35*time.Second)
	defer cancel()
	result := make(chan error, 1)
	remote := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		conn, err := websocket.Accept(w, r, nil)
		if err == nil {
			defer conn.CloseNow()
			err = serve(ctx, conn)
		}
		result <- err
	}))
	defer remote.Close()
	conn, _, err := websocket.Dial(ctx, remote.URL, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer conn.CloseNow()
	var drafts []string
	for {
		_, data, err := conn.Read(ctx)
		if err != nil {
			t.Fatal(err, <-result)
		}
		var e controlapi.DictationEvent
		if err := json.Unmarshal(data, &e); err != nil {
			t.Fatal(err)
		}
		if e.Ready {
			go func() {
				for len(pcm) > 0 {
					n := min(3200, len(pcm))
					frame, _ := json.Marshal(controlapi.DictationFrame{Audio: pcm[:n]})
					if conn.Write(ctx, websocket.MessageText, frame) != nil {
						return
					}
					pcm = pcm[n:]
				}
				_ = conn.Write(ctx, websocket.MessageText, []byte(`{"stop":true}`))
			}()
			continue
		}
		drafts = append(drafts, e.Text)
		if e.Done {
			if err := <-result; err != nil {
				t.Fatal(err)
			}
			return drafts
		}
	}
}

func TestAgyDictation(t *testing.T) {
	home := t.TempDir()
	t.Setenv("HOME", home)
	dir := filepath.Join(home, ".gemini", "antigravity-cli", "daemon")
	if err := os.MkdirAll(dir, 0700); err != nil {
		t.Fatal(err)
	}
	chunk := make(chan struct{}, 1)
	end := make(chan struct{}, 1)
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("X-Codeium-Csrf-Token") != "fixture" || r.Header.Get("Connect-Protocol-Version") != "1" {
			t.Error("missing daemon headers")
		}
		data, _ := io.ReadAll(r.Body)
		const prefix = "/exa.language_server_pb.LanguageServerService/"
		switch strings.TrimPrefix(r.URL.Path, prefix) {
		case "StreamAudioTranscription":
			if len(data) < 5 || int(binary.BigEndian.Uint32(data[1:5])) != len(data)-5 || !bytes.Contains(data, []byte("audio/pcm;rate=16000")) {
				t.Error("invalid setup")
			}
			emit := func(flags byte, message string) {
				_, _ = w.Write(binary.BigEndian.AppendUint32([]byte{flags}, uint32(len(message))))
				_, _ = io.WriteString(w, message)
				w.(http.Flusher).Flush()
			}
			emit(0, `{"ready":{"sessionId":"recording"}}`)
			select {
			case <-chunk:
			case <-r.Context().Done():
				return
			}
			emit(0, `{"transcription":{"text":"hello"}}`)
			select {
			case <-end:
			case <-r.Context().Done():
				return
			}
			emit(0, `{"transcription":{"text":"hello world","isFinal":true}}`)
			emit(0, `{"complete":{}}`)
			emit(2, `{}`)
		case "SendAudioChunk":
			var request struct {
				ID   string `json:"sessionId"`
				Data []byte `json:"data"`
				Seq  *int   `json:"sequenceNumber"`
			}
			if json.Unmarshal(data, &request) != nil || request.ID != "recording" || !bytes.Equal(request.Data, []byte{0, 1}) || request.Seq == nil || *request.Seq != 0 {
				t.Errorf("wrong chunk: %s", data)
			}
			chunk <- struct{}{}
			_, _ = io.WriteString(w, "{}")
		case "EndAudioSession":
			var request struct {
				ID   string `json:"sessionId"`
				Last *int   `json:"lastSequenceNumber"`
			}
			if json.Unmarshal(data, &request) != nil || request.ID != "recording" || request.Last == nil || *request.Last != 0 {
				t.Errorf("wrong end: %s", data)
			}
			end <- struct{}{}
			_, _ = io.WriteString(w, "{}")
		default:
			t.Error("wrong method", r.URL.Path)
		}
	}))
	defer server.Close()
	discovery := fmt.Sprintf(`{"schemaVersion":1,"protocolVersion":1,"pid":%d,"port":%d,"csrfToken":"fixture"}`, os.Getpid(), server.Listener.Addr().(*net.TCPAddr).Port)
	if err := os.WriteFile(filepath.Join(dir, "cli-server.json"), []byte(discovery), 0600); err != nil {
		t.Fatal(err)
	}
	b := &Bridge{agents: map[string]*agentProcess{"agy": {cfg: AgentConfig{Kind: "agy", Command: "agy", Args: []string{"acp"}}}}}
	drafts := testDictation(t, []byte{0, 1}, func(ctx context.Context, conn *websocket.Conn) error {
		return b.ServeDictation(ctx, "agy", conn)
	})
	if strings.Join(drafts, "|") != "hello|hello world|hello world" {
		t.Fatal(drafts)
	}
}

func TestAudioTerminalError(t *testing.T) {
	body := []byte(`{"error":{"code":"unavailable"}}`)
	data := append(binary.BigEndian.AppendUint32([]byte{2}, uint32(len(body))), body...)
	if _, _, err := nextAudioEvent(bytes.NewReader(data)); err == nil {
		t.Fatal("ignored Connect error")
	}
}
