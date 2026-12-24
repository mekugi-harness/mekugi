package acpbridge

import (
	"bytes"
	json "encoding/json/v2"
	"io"
	"os"
	"path/filepath"
	"strings"
)

const (
	defaultAgyContextWindow = int64(1_000_000)
	agyUsageTailChunkBytes  = 64 << 10
	agyUsageTailMaxScan     = 4 << 20
)

type agyTranscriptUsageLine struct {
	Type            string `json:"type"`
	Model           string `json:"model"`
	InputTokens     int64  `json:"input_tokens"`
	CacheReadTokens int64  `json:"cache_read_tokens"`
	OutputTokens    int64  `json:"output_tokens"`
}

// resolveAgyTranscriptPath returns the expected transcript.jsonl path for an
// agy conversation ID, honoring --gemini-dir / --app-data-dir flags in cfg.Args.
func resolveAgyTranscriptPath(cfg AgentConfig, sessionID string) (string, bool) {
	if sessionID == "" || strings.ContainsAny(sessionID, `/\`) || strings.Contains(sessionID, "..") {
		return "", false
	}
	dataDir, ok := resolveAgyDataDir(cfg)
	if !ok {
		return "", false
	}
	return filepath.Join(dataDir, "brain", sessionID, ".system_generated", "logs", "transcript.jsonl"), true
}

// readAgyTranscriptUsageWithModel scans backwards from EOF of an agy
// conversation's transcript.jsonl to recover the most recent PLANNER_RESPONSE
// context usage and model identifier.
func readAgyTranscriptUsageWithModel(cfg AgentConfig, sessionID string) (used int64, modelID string, ok bool) {
	path, valid := resolveAgyTranscriptPath(cfg, sessionID)
	if !valid {
		return 0, "", false
	}
	return readAgyTranscriptUsageFromFile(path)
}

func readAgyTranscriptUsageFromFile(path string) (int64, string, bool) {
	f, err := os.Open(path)
	if err != nil {
		return 0, "", false
	}
	defer func() { _ = f.Close() }()

	info, err := f.Stat()
	if err != nil || info.Size() <= 0 {
		return 0, "", false
	}

	fileSize := info.Size()
	readPos := fileSize
	scanned := int64(0)
	var carry []byte

	for readPos > 0 && scanned < agyUsageTailMaxScan {
		chunkSize := int64(agyUsageTailChunkBytes)
		if chunkSize > readPos {
			chunkSize = readPos
		}
		if scanned+chunkSize > agyUsageTailMaxScan {
			chunkSize = agyUsageTailMaxScan - scanned
		}
		readPos -= chunkSize
		scanned += chunkSize

		buf := make([]byte, chunkSize)
		n, readErr := f.ReadAt(buf, readPos)
		if readErr != nil && readErr != io.EOF {
			return 0, "", false
		}
		buf = buf[:n]
		if len(carry) > 0 {
			combined := make([]byte, len(buf)+len(carry))
			copy(combined, buf)
			copy(combined[len(buf):], carry)
			buf = combined
		}

		// Scan complete lines from the end backwards; keep the leading partial
		// fragment (if readPos > 0) for the next chunk.
		end := len(buf)
		for end > 0 {
			nl := bytes.LastIndexByte(buf[:end], '\n')
			if nl < 0 {
				break
			}
			line := bytes.TrimSpace(buf[nl+1 : end])
			if used, model, found := parseAgyTranscriptUsageLine(line); found {
				return used, model, true
			}
			end = nl
		}
		if readPos == 0 {
			line := bytes.TrimSpace(buf[:end])
			if used, model, found := parseAgyTranscriptUsageLine(line); found {
				return used, model, true
			}
			break
		}
		carry = append(carry[:0], buf[:end]...)
	}

	return 0, "", false
}

func parseAgyTranscriptUsageLine(line []byte) (int64, string, bool) {
	if len(line) == 0 || !bytes.Contains(line, []byte(`"PLANNER_RESPONSE"`)) {
		return 0, "", false
	}
	var row agyTranscriptUsageLine
	if err := json.Unmarshal(line, &row); err != nil {
		return 0, "", false
	}
	if row.Type != "PLANNER_RESPONSE" {
		return 0, "", false
	}
	if row.InputTokens <= 0 && row.CacheReadTokens <= 0 {
		return 0, "", false
	}
	used := row.InputTokens + row.CacheReadTokens
	if row.OutputTokens > 0 {
		used += row.OutputTokens
	}
	return used, row.Model, used > 0
}
