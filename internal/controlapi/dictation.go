package controlapi

import (
	"context"
	json "encoding/json/v2"
	"errors"
	"net/http"
	"time"

	"github.com/coder/websocket"
)

const (
	DictationPath       = "/api/dictation"
	DictationProtocol   = "mekugi.dictation.v1"
	DictationLimit      = 16000 * 2 * 210 // 3m30s of mono 16 kHz PCM16
	DictationFrameLimit = 32 << 10
)

// Each connection carries one recording. A close without Stop discards it.
type DictationFrame struct {
	Audio []byte `json:"audio,omitempty"`
	Stop  bool   `json:"stop,omitempty"`
}

// Text is a full draft replacement. Only Done commits text to the editor.
type DictationEvent struct {
	AgyStarting bool   `json:"agyStarting,omitempty"`
	Ready       bool   `json:"ready,omitempty"`
	Text        string `json:"text,omitempty"`
	Done        bool   `json:"done,omitempty"`
	Failure     string `json:"failure,omitempty"`
}

// PCMRecording validates an ordered stream of mono PCM16 up to Stop.
type PCMRecording struct {
	bytes  int
	Frames int
}

func (r *PCMRecording) Read(ctx context.Context, conn *websocket.Conn) (DictationFrame, error) {
	var frame DictationFrame
	typ, data, err := conn.Read(ctx)
	if err != nil {
		return frame, err
	}
	if typ == websocket.MessageText && json.Unmarshal(data, &frame, json.RejectUnknownMembers(true)) == nil {
		n := len(frame.Audio)
		if frame.Stop && n == 0 && r.Frames > 0 {
			return frame, nil
		}
		if !frame.Stop && n > 0 && n%2 == 0 && r.bytes+n <= DictationLimit {
			r.bytes += n
			r.Frames++
			return frame, nil
		}
	}
	return frame, errors.New("invalid dictation frame")
}

func WriteDictation(ctx context.Context, conn *websocket.Conn, event DictationEvent) error {
	ctx, cancel := context.WithTimeout(ctx, 5*time.Second)
	defer cancel()
	data, err := json.Marshal(event)
	if err != nil {
		return err
	}
	return conn.Write(ctx, websocket.MessageText, data)
}

func DialDictation(ctx context.Context, transport *http.Transport, target []byte) (*websocket.Conn, error) {
	ctx, cancel := context.WithTimeout(ctx, 10*time.Second)
	defer cancel()
	conn, _, err := websocket.Dial(ctx, "ws://session"+DictationPath, &websocket.DialOptions{
		HTTPClient:   &http.Client{Transport: transport, CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse }},
		HTTPHeader:   http.Header{ProtocolHeader: {ProtocolVersion}},
		Subprotocols: []string{DictationProtocol},
	})
	if err != nil {
		return nil, err
	}
	if conn.Subprotocol() != DictationProtocol {
		conn.CloseNow()
		return nil, http.ErrNotSupported
	}
	if err := conn.Write(ctx, websocket.MessageText, target); err != nil {
		conn.CloseNow()
		return nil, err
	}
	conn.SetReadLimit(256 << 10)
	return conn, nil
}
