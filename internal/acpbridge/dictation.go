package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"strconv"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

type pcmRecording struct {
	bytes  int
	frames int
}

func (r *pcmRecording) read(ctx context.Context, conn *websocket.Conn) (controlapi.DictationFrame, error) {
	var frame controlapi.DictationFrame
	typ, data, err := conn.Read(ctx)
	if err != nil {
		return frame, err
	}
	if typ == websocket.MessageText && json.Unmarshal(data, &frame, json.RejectUnknownMembers(true)) == nil {
		n := len(frame.Audio)
		if frame.Stop && n == 0 && r.frames > 0 {
			return frame, nil
		}
		if !frame.Stop && n > 0 && n%2 == 0 && r.bytes+n <= controlapi.DictationLimit {
			r.bytes += n
			r.frames++
			return frame, nil
		}
	}
	return frame, errors.New("invalid dictation frame")
}

var errGeminiSpeech = errors.New("Gemini dictation failed. Check the selected account and try again.")

// ServeGeminiDictation keeps credentials in the signed-in adapter. Each
// recording has a private ID, unrelated to ACP sessions and chat turns.
func (b *Bridge) ServeGeminiDictation(ctx context.Context, agentID string, target map[string]jsontext.Value, conn *websocket.Conn) error {
	agent := b.agents[agentID]
	if agent == nil || agent.cfg.Kind != "gemini" || len(target) != 1 {
		return errGeminiSpeech
	}
	var key, value string
	for k, v := range target {
		if (k != "accountId" && k != "sessionId") || json.Unmarshal(v, &value) != nil || value == "" {
			return errGeminiSpeech
		}
		key = k
	}
	ctx, cancel := context.WithTimeout(ctx, 4*time.Minute)
	defer cancel()
	proc, err := agent.ensureProcess(ctx, true)
	if err != nil {
		return errGeminiSpeech
	}
	id := strconv.FormatInt(proc.nextID.Add(1), 10)
	ref, _ := json.Marshal(map[string]string{"id": id})
	open, _ := json.Marshal(map[string]string{"id": id, key: value})
	defer proc.notify("dictation/close", ref)
	// Drain the socket independently of the Google handshake and uploads.
	// A disconnect must abort even an outstanding read on the adapter.
	frames := make(chan controlapi.DictationFrame, 32)
	readerDone := make(chan struct{})
	go func() {
		defer close(readerDone)
		defer cancel()
		var recording pcmRecording
		for {
			frame, err := recording.read(ctx, conn)
			if err != nil {
				return
			}
			select {
			case frames <- frame:
			case <-ctx.Done():
				return
			}
			if frame.Stop {
				<-conn.CloseRead(ctx).Done()
				return
			}
		}
	}()
	defer func() { cancel(); <-readerDone }()
	startup, stop := context.WithTimeout(ctx, 25*time.Second)
	reply, err := proc.call(startup, "dictation/open", open)
	stop()
	if err != nil || reply.Error != nil {
		return errGeminiSpeech
	}
	if err := controlapi.WriteDictation(ctx, conn, controlapi.DictationEvent{Ready: true}); err != nil {
		return err
	}
	sent := make(chan error, 1)
	go func() {
		err := proc.sendSpeech(ctx, id, frames)
		sent <- err
		close(sent)
		if err != nil {
			cancel()
		}
	}()
	defer func() { cancel(); <-sent }()
	for {
		msg, err := proc.call(ctx, "dictation/read", ref)
		var event controlapi.DictationEvent
		if err != nil || msg.Error != nil || json.Unmarshal(msg.Result, &event) != nil || len(event.Text) > 64<<10 || event.Ready || event.Failure != "" {
			return errGeminiSpeech
		}
		if event.Done {
			if err := <-sent; err != nil {
				return errGeminiSpeech
			}
			return controlapi.WriteDictation(ctx, conn, event)
		}
		if err := controlapi.WriteDictation(ctx, conn, event); err != nil {
			return err
		}
	}
}

// Coalesce frames accumulated during the previous POST. Keep one request in
// flight so WebChannel offsets stay ordered even on a high latency link.
func (p *runningProc) sendSpeech(ctx context.Context, id string, frames <-chan controlapi.DictationFrame) error {
	for {
		var batch struct {
			ID    string   `json:"id"`
			Audio [][]byte `json:"audio"`
			Stop  bool     `json:"stop"`
		}
		batch.ID = id
		for {
			select {
			case <-ctx.Done():
				return ctx.Err()
			case frame := <-frames:
				if frame.Stop {
					batch.Stop = true
					break
				}
				batch.Audio = append(batch.Audio, frame.Audio)
				if len(frames) > 0 && len(batch.Audio) < 8 {
					continue
				}
			}
			break
		}
		data, err := json.Marshal(batch)
		if err != nil {
			return err
		}
		msg, err := p.call(ctx, "dictation/send", data)
		if err != nil || msg.Error != nil {
			return errGeminiSpeech
		}
		if batch.Stop {
			return nil
		}
	}
}
