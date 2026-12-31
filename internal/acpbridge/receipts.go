package acpbridge

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"net/http"
	"net/url"
	"strings"
)

const maxReceiptFileBytes = 2 << 20

type storedCodeModeReceipt struct {
	Version      int            `json:"version"`
	Items        jsontext.Value `json:"items,omitzero"`
	Ops          jsontext.Value `json:"ops,omitzero"`
	MCPSessionID string         `json:"mcpSessionId,omitempty"`
}

type codeModeReceipt struct {
	Items        jsontext.Value
	Ops          jsontext.Value
	MCPSessionID string
}

func (r codeModeReceipt) empty() bool {
	return len(r.Items) == 0 && len(r.Ops) == 0
}

type receiptLookupRequest struct {
	Code   string `json:"code"`
	Output string `json:"output"`
}

// fetchCodeModeReceipt asks `mekugi-app-server --code-mode-mcp` for the
// structured receipt persisted for an `exec` or `wait` result. Supports v2 native
// Codex ThreadItem arrays as well as legacy v1 ops arrays.
func (b *Bridge) fetchCodeModeReceipt(parent context.Context, rawCode, rawOutput string) (codeModeReceipt, bool) {
	base := b.codeModeMCPBaseURL()
	if base == "" || rawCode == "" || rawOutput == "" {
		return codeModeReceipt{}, false
	}
	payload, err := json.Marshal(&receiptLookupRequest{
		Code:   rawCode,
		Output: rawOutput,
	})
	if err != nil {
		return codeModeReceipt{}, false
	}
	ctx, cancel := context.WithTimeout(parent, figureUpstreamTimeout)
	defer cancel()

	req, err := http.NewRequestWithContext(ctx, http.MethodPost, base+"/receipts/lookup", bytes.NewReader(payload))
	if err != nil {
		return codeModeReceipt{}, false
	}
	req.Header.Set("Content-Type", "application/json")
	if b.figureUpstreamToken != "" {
		req.Header.Set("Authorization", "Bearer "+b.figureUpstreamToken)
	}
	resp, err := b.httpClient.Do(req)
	if err != nil {
		return codeModeReceipt{}, false
	}
	defer func() { _ = resp.Body.Close() }()

	if resp.StatusCode != http.StatusOK {
		_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
		return codeModeReceipt{}, false
	}
	data, err := io.ReadAll(io.LimitReader(resp.Body, maxReceiptFileBytes+1))
	if err != nil || len(data) == 0 || len(data) > maxReceiptFileBytes {
		return codeModeReceipt{}, false
	}
	var rec storedCodeModeReceipt
	if err := json.Unmarshal(data, &rec); err != nil {
		return codeModeReceipt{}, false
	}
	if rec.Version == 2 && len(rec.Items) > 0 && rec.Items.Kind() == '[' {
		return codeModeReceipt{Items: rec.Items, MCPSessionID: rec.MCPSessionID}, true
	}
	if rec.Version == 1 && len(rec.Ops) > 0 && rec.Ops.Kind() == '[' {
		return codeModeReceipt{Ops: rec.Ops, MCPSessionID: rec.MCPSessionID}, true
	}
	return codeModeReceipt{}, false
}


func (b *Bridge) bindMCPSessionOwner(parent context.Context, acpSessionID, mcpSessionID string) {
	if acpSessionID == "" || mcpSessionID == "" {
		return
	}
	if strings.ContainsAny(mcpSessionID, "/\\") || strings.Contains(mcpSessionID, "..") {
		return
	}
	b.mu.Lock()
	if b.boundMCPSessions[mcpSessionID] == acpSessionID {
		b.mu.Unlock()
		return
	}
	b.mu.Unlock()

	base := b.codeModeMCPBaseURL()
	if base == "" {
		return
	}
	payload, err := json.Marshal(map[string]string{"acpSessionId": acpSessionID})
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(parent, figureUpstreamTimeout)
	defer cancel()
	endpoint := base + "/sessions/" + url.PathEscape(mcpSessionID) + "/owner"
	req, err := http.NewRequestWithContext(ctx, http.MethodPost, endpoint, bytes.NewReader(payload))
	if err != nil {
		return
	}
	req.Header.Set("Content-Type", "application/json")
	if b.figureUpstreamToken != "" {
		req.Header.Set("Authorization", "Bearer "+b.figureUpstreamToken)
	}
	resp, err := b.httpClient.Do(req)
	if err != nil {
		return
	}
	defer func() { _ = resp.Body.Close() }()
	_, _ = io.Copy(io.Discard, io.LimitReader(resp.Body, 4096))
	if resp.StatusCode >= http.StatusOK && resp.StatusCode < http.StatusMultipleChoices {
		b.mu.Lock()
		b.boundMCPSessions[mcpSessionID] = acpSessionID
		b.mu.Unlock()
	}
}

// Receipt keys use the original source for exec and the cell ID for wait.
func receiptSource(toolName string, rawInput jsontext.Value) (string, bool) {
	var input struct {
		Server string         `json:"serverName,case:ignore"`
		Tool   string         `json:"toolName,case:ignore"`
		Args   jsontext.Value `json:"arguments,case:ignore"`
	}
	if json.Unmarshal(rawInput, &input) != nil {
		return "", false
	}
	var args struct {
		Code   string `json:"code"`
		CellID string `json:"cell_id"`
	}
	raw := input.Args
	if input.Server == "" && input.Tool == "" {
		name := strings.ToLower(toolName)
		if !strings.Contains(name, "mekugi-code-mode") {
			return "", false
		}
		switch {
		case strings.HasSuffix(name, "exec"):
			input.Tool = "exec"
		case strings.HasSuffix(name, "wait"):
			input.Tool = "wait"
		}
		raw = rawInput
	} else if input.Server != "mekugi-code-mode" && input.Server != "mekugi-mcp" {
		return "", false
	}
	if raw.Kind() == '"' {
		var inner string
		if json.Unmarshal(raw, &inner) != nil {
			return "", false
		}
		raw = []byte(inner)
	}
	if json.Unmarshal(raw, &args) != nil {
		return "", false
	}
	switch input.Tool {
	case "exec":
		return args.Code, args.Code != ""
	case "wait":
		return "wait:" + args.CellID, args.CellID != ""
	}
	return "", false
}

// extractToolOutputText extracts the text payload from ACP tool rawOutput or content.
func extractToolOutputText(rawOutput jsontext.Value, content jsontext.Value) string {
	if len(rawOutput) > 0 {
		if rawOutput.Kind() == '"' {
			var s string
			if json.Unmarshal(rawOutput, &s) == nil && s != "" {
				return s
			}
		}
		if rawOutput.Kind() == '{' {
			var obj struct {
				Text    string `json:"text"`
				Output  string `json:"output"`
				Content []struct {
					Type string `json:"type"`
					Text string `json:"text"`
				} `json:"content"`
			}
			if json.Unmarshal(rawOutput, &obj) == nil {
				if obj.Text != "" {
					return obj.Text
				}
				if obj.Output != "" {
					return obj.Output
				}
				for _, c := range obj.Content {
					if c.Type == "text" && c.Text != "" {
						return c.Text
					}
				}
			}
		}
	}
	if len(content) > 0 && content.Kind() == '[' {
		var blocks []struct {
			Type    string `json:"type"`
			Text    string `json:"text"`
			Content struct {
				Type string `json:"type"`
				Text string `json:"text"`
			} `json:"content"`
		}
		if json.Unmarshal(content, &blocks) == nil {
			for _, b := range blocks {
				if b.Type == "content" && b.Content.Type == "text" && b.Content.Text != "" {
					return b.Content.Text
				}
				if b.Type == "text" && b.Text != "" {
					return b.Text
				}
			}
		}
	}
	return ""
}
