package launch

import (
	"context"
	json "encoding/json/v2"
	"errors"
	"io"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
)

type nativeDictation struct {
	thread               string
	editor               *composer.Editor
	revision, attachment uint64
	cancel               context.CancelFunc
	stop                 chan struct{}
	finish               func()
	ready                bool
	preview              string
}

type dictationUpdate struct {
	source *nativeDictation
	event  controlapi.DictationEvent
}

func (d *nativeDictation) stopping() bool {
	select {
	case <-d.stop:
		return true
	default:
		return false
	}
}

func (d *nativeDictation) status() string {
	if d.stopping() {
		return "Finishing dictation · Esc cancel"
	}
	if !d.ready {
		return "Connecting microphone · Esc cancel"
	}
	return "F5 stop · Esc cancel · " + d.preview
}

func (c *nativeClient) canDictate() bool {
	v := c.event.Frame.View
	return !c.reconnecting && v.Input.ID != "" && v.ReadOnly == sessionpresentation.Editable && !v.Admission.ReadOnly &&
		c.secretKey == "" && v.Questions.Call == nil && !v.Approvals.Open && v.PromptDraft.Call == "" && v.PromptDraft.Request == "" &&
		c.handoff == nil
}

func (c *nativeClient) cancelDictation() {
	c.dictation.cancel()
	c.dictation = nil
}

func (c *nativeClient) dictationKey(key string) bool {
	d := c.dictation
	switch key {
	case "\x1b", "\x03":
		c.cancelDictation()
	case "\r", "\x1b[15~":
		if !d.ready {
			c.cancelDictation()
		} else {
			d.finish()
		}
	case "\t":
		// Never queue a draft while recording.
	default:
		c.cancelDictation()
		return false
	}
	return true
}

func (c *nativeClient) beginDictation() {
	editor, target := c.selectedEditor()
	conn, ok := c.connection.(*directNativeConnection)
	if !ok || !c.canDictate() || strings.HasPrefix(editor.Text, "!") || c.dictation != nil {
		return
	}
	if os.Getenv("SSH_CONNECTION") != "" && (runtime.GOOS == "darwin" || os.Getenv("PULSE_SERVER") == "") {
		c.notice = "Dictation needs a forwarded microphone over SSH"
		return
	}
	ctx, cancel := context.WithCancel(c.ctx)
	socket := conn.opts.socket
	d := &nativeDictation{thread: c.event.Frame.View.Input.ID, editor: editor, revision: target.Revision, attachment: c.event.Frame.View.Version.Attachment, cancel: cancel, stop: make(chan struct{})}
	d.finish = sync.OnceFunc(func() { close(d.stop) })
	c.dictation = d
	c.workers.Go(func() {
		report := func(e controlapi.DictationEvent) {
			select {
			case c.runtime.messages <- nativeClientMessage{dictation: &dictationUpdate{d, e}}:
			case <-ctx.Done():
			}
		}
		if err := d.run(ctx, socket, report); err != nil {
			report(controlapi.DictationEvent{Failure: err.Error()})
		}
	})
}

func (c *nativeClient) updateDictation(update dictationUpdate) {
	d := c.dictation
	if update.source != d {
		return
	}
	defer c.refresh(time.Now())
	event := update.event
	switch {
	case event.Ready:
		d.ready = true
		d.preview = "Listening…"
	case event.Failure != "":
		c.cancelDictation()
		c.notice = textsanitize.Safe(event.Failure, false)
	case event.Done:
		c.cancelDictation()
		text := strings.TrimSpace(textsanitize.Safe(event.Text, false))
		editor, target := c.selectedEditor()
		if !d.stopping() || !c.canDictate() || editor != d.editor || d.revision != target.Revision || d.thread != c.event.Frame.View.Input.ID || d.attachment != c.event.Frame.View.Version.Attachment {
			return
		}
		if text == "" {
			c.notice = "No speech detected"
			return
		}
		editor.Record()
		editor.InsertText(text)
	default:
		text := []rune(textsanitize.Safe(event.Text, false))
		d.preview = string(text[max(0, len(text)-60):])
	}
}

var errDictation = errors.New("Dictation disconnected · check the session server")
var errMicrophone = errors.New("Cannot record · check ffmpeg and microphone access")

// Run one capture on the terminal host. No audio files, provider credentials
// or microphone access before the selected thread has been admitted.
func (d *nativeDictation) run(parent context.Context, socket string, report func(controlapi.DictationEvent)) error {
	ctx, cancel := context.WithTimeout(parent, 4*time.Minute)
	defer cancel()
	transport := controlapi.ControlTransport(socket)
	defer transport.CloseIdleConnections()
	target, err := json.Marshal(map[string]string{"thread": d.thread})
	if err != nil {
		return errDictation
	}
	ws, err := controlapi.DialDictation(ctx, transport, target)
	if err != nil {
		return errDictation
	}
	defer ws.CloseNow()
	var recording chan error
	for {
		_, data, err := ws.Read(ctx)
		if err != nil {
			if recording != nil && ctx.Err() != nil {
				if captureErr := <-recording; captureErr != nil {
					return captureErr
				}
			}
			return errDictation
		}
		var e controlapi.DictationEvent
		if json.Unmarshal(data, &e) != nil {
			return errDictation
		}
		if e.Ready {
			if recording != nil {
				return errDictation
			}
			recording = make(chan error, 1)
			go func() {
				err := d.capture(ctx, ws)
				recording <- err
				close(recording)
				if err != nil {
					cancel()
				}
			}()
			defer func() { cancel(); <-recording }()
		}
		report(e)
		if e.Done || e.Failure != "" {
			return nil
		}
	}
}

func (d *nativeDictation) capture(ctx context.Context, ws *websocket.Conn) error {
	format, device := "pulse", "default"
	if runtime.GOOS == "darwin" {
		format, device = "avfoundation", ":default"
	}
	mic, release := context.WithCancel(ctx)
	defer release()
	cmd := exec.CommandContext(mic, "ffmpeg", "-nostdin", "-loglevel", "error", "-f", format, "-i", device, "-ac", "1", "-ar", "16000", "-f", "s16le", "pipe:1")
	pcm, err := cmd.StdoutPipe()
	if err != nil || cmd.Start() != nil {
		return errMicrophone
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		select {
		case <-d.stop:
			release()
		case <-mic.Done():
		}
	}()
	defer func() { release(); _ = cmd.Wait(); <-done }()
	frame := make([]byte, 3200)
	// Finish at 200 seconds, leaving headroom for the provider's close.
	for remaining := 200 * 16000 * 2; remaining > 0; {
		n, readErr := io.ReadFull(pcm, frame)
		remaining -= n
		if n > 0 {
			payload, err := json.Marshal(controlapi.DictationFrame{Audio: frame[:n]})
			if err != nil || ws.Write(ctx, websocket.MessageText, payload) != nil {
				return errDictation
			}
		}
		if readErr != nil {
			if !d.stopping() {
				return errMicrophone
			}
			break
		}
	}
	d.finish()
	if ws.Write(ctx, websocket.MessageText, []byte(`{"stop":true}`)) != nil {
		return errDictation
	}
	return nil
}
