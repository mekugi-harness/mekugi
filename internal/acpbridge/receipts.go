package acpbridge

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"io"
	"net/http"
	"strings"
)

const maxReceiptFileBytes = 2 << 20

type storedCodeModeReceipt struct {
	Version int            `json:"version"`
	Items   jsontext.Value `json:"items,omitzero"`
	Ops     jsontext.Value `json:"ops,omitzero"`
}

type codeModeReceipt struct {
	Items jsontext.Value
	Ops   jsontext.Value
}

func (r codeModeReceipt) empty() bool {
	return len(r.Items) == 0 && len(r.Ops) == 0
}

type receiptLookupRequest struct {
	Code   string `json:"code"`
	Output string `json:"output"`
}

// fetchCodeModeReceipt asks `mekugi-app-server --code-mode-mcp` for the
// structured receipt persisted for a completed `exec` call. Supports v2 native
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
		return codeModeReceipt{Items: rec.Items}, true
	}
	if rec.Version == 1 && len(rec.Ops) > 0 && rec.Ops.Kind() == '[' {
		return codeModeReceipt{Ops: rec.Ops}, true
	}
	return codeModeReceipt{}, false
}

// extractCodeModeExecCode returns the raw JS code if rawInput represents a
// `mekugi-code-mode` `exec` MCP tool call.
func extractCodeModeExecCode(toolName string, rawInput jsontext.Value) (string, bool) {
	if len(rawInput) == 0 || rawInput.Kind() != '{' {
		return "", false
	}
	var envelope struct {
		ServerName string         `json:"ServerName"`
		ToolName   string         `json:"ToolName"`
		Arguments  jsontext.Value `json:"Arguments"`
		Code       string         `json:"code"`
	}
	if err := json.Unmarshal(rawInput, &envelope); err != nil {
		return "", false
	}
	// Wrapped agy call_mcp_tool shape: { ServerName: "mekugi-code-mode", ToolName: "exec", Arguments: { code } }
	if envelope.ServerName != "" || envelope.ToolName != "" {
		if envelope.ServerName != "mekugi-code-mode" && envelope.ServerName != "mekugi-mcp" {
			return "", false
		}
		if envelope.ToolName != "exec" {
			return "", false
		}
		return extractCodeField(envelope.Arguments)
	}
	// Direct MCP tool shape (e.g. mcp__mekugi-code-mode__exec): { code }
	lower := strings.ToLower(toolName)
	if strings.Contains(lower, "mekugi-code-mode") && strings.HasSuffix(lower, "exec") && envelope.Code != "" {
		return envelope.Code, true
	}
	return "", false
}

func extractCodeField(raw jsontext.Value) (string, bool) {
	if len(raw) == 0 {
		return "", false
	}
	if raw.Kind() == '"' {
		var s string
		if json.Unmarshal(raw, &s) == nil && s != "" {
			var inner struct {
				Code string `json:"code"`
			}
			if json.Unmarshal([]byte(s), &inner) == nil && inner.Code != "" {
				return inner.Code, true
			}
		}
		return "", false
	}
	if raw.Kind() == '{' {
		var inner struct {
			Code string `json:"code"`
		}
		if json.Unmarshal(raw, &inner) == nil && inner.Code != "" {
			return inner.Code, true
		}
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
