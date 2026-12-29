package connector

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"io"
	"net/http"
	"os/exec"
	"path/filepath"
	"sync"
	"time"

	"github.com/coder/websocket"
	"github.com/mekugi-harness/mekugi/internal/controlapi"
)

func (c *Connector) geminiCommand(ctx context.Context) *exec.Cmd {
	if filepath.Ext(c.geminiRunner) == ".ts" {
		return exec.CommandContext(ctx, "bun", c.geminiRunner)
	}
	return exec.CommandContext(ctx, c.geminiRunner)
}

func (c *Connector) syncGeminiAccounts(ctx context.Context, w http.ResponseWriter, r *http.Request) {
	// The connector is the only writer. A sync never tears down a recording
	// or a running turn, which each have their own snapshot of the jar.
	body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 1<<20))
	params := jsontext.Value(body)
	if err != nil || params.Kind() != '{' || !params.IsValid() {
		http.Error(w, "Invalid Gemini account request.", http.StatusBadRequest)
		return
	}
	data, err := json.Marshal(struct {
		Op     string         `json:"op"`
		Params jsontext.Value `json:"params"`
	}{"sync", params})
	if err != nil {
		http.Error(w, "Invalid Gemini account request.", http.StatusBadRequest)
		return
	}
	ctx, cancel := context.WithTimeout(ctx, 2*time.Minute)
	defer cancel()
	cmd := c.geminiCommand(ctx)
	cmd.Stdin = bytes.NewReader(append(data, '\n'))
	// A tab discovering accounts while another imports cookies must see
	// the settled result, not mistake a busy connector for a disabled one.
	c.geminiSync.Lock()
	output, err := cmd.Output()
	c.geminiSync.Unlock()
	// Whitelist the reply. Neither credentials nor worker diagnostics are
	// safe to echo to the UI or include in a log.
	var reply struct {
		Result *struct {
			Synced   []string `json:"synced"`
			Accounts []struct {
				ID    string `json:"id"`
				Email string `json:"email"`
			} `json:"accounts"`
		} `json:"result"`
	}
	if err != nil || json.Unmarshal(output, &reply) != nil || reply.Result == nil {
		http.Error(w, "Gemini sync failed. Check Google sign-in and the Mekugi Devbox connection.", http.StatusBadGateway)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	_ = json.MarshalWrite(w, reply.Result)
}

func (c *Connector) geminiSpeech(parent context.Context, id string, conn *websocket.Conn) error {
	ctx, cancel := context.WithTimeout(parent, 4*time.Minute)
	defer cancel()
	cmd := c.geminiCommand(ctx)
	in, err := cmd.StdinPipe()
	if err != nil {
		return err
	}
	defer in.Close()
	out, err := cmd.StdoutPipe()
	if err != nil {
		return err
	}
	if err := cmd.Start(); err != nil {
		return err
	}
	var workers sync.WaitGroup
	defer func() {
		cancel()
		workers.Wait()
		_ = cmd.Wait()
	}()
	start, err := json.Marshal(struct {
		Op        string `json:"op"`
		AccountID string `json:"accountId"`
	}{"speech", id})
	if err != nil {
		return err
	}
	if _, err = in.Write(append(start, '\n')); err != nil {
		return err
	}
	// Drain the socket even during startup and after Stop. A disappearing
	// client must cancel an outstanding upload or speech stream.
	frames := make(chan controlapi.DictationFrame, 32)
	workers.Go(func() {
		defer cancel()
		var recording controlapi.PCMRecording
		for {
			frame, err := recording.Read(ctx, conn)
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
	})

	// Only one WebChannel POST at a time. Coalesce frames received while
	// waiting for its acknowledgement, independently of transcript updates.
	ready := make(chan struct{}, 1)
	workers.Go(func() {
		for {
			select {
			case <-ctx.Done():
				return
			case <-ready:
			}
			var batch struct {
				Audio [][]byte `json:"audio"`
				Stop  bool     `json:"stop"`
			}
			for {
				select {
				case <-ctx.Done():
					return
				case frame := <-frames:
					if frame.Stop {
						batch.Stop = true
					} else {
						batch.Audio = append(batch.Audio, frame.Audio)
						if len(frames) > 0 && len(batch.Audio) < 8 {
							continue
						}
					}
				}
				break
			}
			line, err := json.Marshal(batch)
			if err == nil {
				_, err = in.Write(append(line, '\n'))
			}
			if err != nil {
				cancel()
				return
			}
			if batch.Stop {
				return
			}
		}
	})
	scanner := bufio.NewScanner(out)
	scanner.Buffer(nil, 256<<10)
	startup := time.AfterFunc(25*time.Second, cancel)
	defer startup.Stop()
	for scanner.Scan() {
		var reply struct {
			Result *struct {
				controlapi.DictationEvent
				Sent bool `json:"sent"`
			} `json:"result"`
		}
		if json.Unmarshal(scanner.Bytes(), &reply) != nil || reply.Result == nil || len(reply.Result.Text) > 64<<10 {
			return errors.New("invalid Gemini speech reply")
		}
		event := reply.Result
		if !event.Sent {
			if err := controlapi.WriteDictation(ctx, conn, event.DictationEvent); err != nil {
				return err
			}
		}
		if event.Done {
			return nil
		}
		if event.Ready || event.Sent {
			startup.Stop()
			select {
			case ready <- struct{}{}:
			case <-ctx.Done():
				return ctx.Err()
			}
		}
	}
	return io.ErrUnexpectedEOF
}
