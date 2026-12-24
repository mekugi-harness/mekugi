package acpbridge

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"os"
	"path/filepath"
	"strings"
)

const maxReceiptFileBytes = 2 << 20

type storedCodeModeReceipt struct {
	Version int            `json:"version"`
	Ops     jsontext.Value `json:"ops"`
}

// codeModeReceiptKey matches codex-app-server's code_mode_mcp receipt key:
// first 32 hex chars of sha256(rawCode + "\0" + rawOutput).
func codeModeReceiptKey(rawCode, rawOutput string) string {
	h := sha256.New()
	_, _ = h.Write([]byte(rawCode))
	_, _ = h.Write([]byte{0})
	_, _ = h.Write([]byte(rawOutput))
	sum := h.Sum(nil)
	return hex.EncodeToString(sum[:16])
}

// loadCodeModeReceipt loads the structured ops array persisted by
// `mekugi-app-server --code-mode-mcp` for a completed `exec` call.
func loadCodeModeReceipt(figureDir, rawCode, rawOutput string) (jsontext.Value, bool) {
	if figureDir == "" || rawCode == "" || rawOutput == "" {
		return nil, false
	}
	key := codeModeReceiptKey(rawCode, rawOutput)
	path := filepath.Join(figureDir, "receipts", key+".json")
	info, err := os.Lstat(path)
	if err != nil || !info.Mode().IsRegular() || info.Size() <= 0 || info.Size() > maxReceiptFileBytes {
		return nil, false
	}
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, false
	}
	var rec storedCodeModeReceipt
	if err := json.Unmarshal(data, &rec); err != nil || rec.Version != 1 || len(rec.Ops) == 0 || rec.Ops.Kind() != '[' {
		return nil, false
	}
	return rec.Ops, true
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
