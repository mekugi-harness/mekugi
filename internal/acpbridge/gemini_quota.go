package acpbridge

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"fmt"
	"math"
	"strings"
	"time"
)

type geminiAuthUsageWindow struct {
	RemainingPercent *float64 `json:"remainingPercent"`
	UsedPercent      *float64 `json:"usedPercent"`
	ResetsAt         string   `json:"resetsAt"`
}

type geminiAuthUsage struct {
	FiveHour *geminiAuthUsageWindow `json:"fiveHour"`
	Weekly   *geminiAuthUsageWindow `json:"weekly"`
}

type geminiAuthAccount struct {
	ID        string           `json:"id"`
	Email     string           `json:"email"`
	Connected bool             `json:"connected"`
	Usage     *geminiAuthUsage `json:"usage"`
}

type geminiAuthResponse struct {
	Authenticated *bool               `json:"authenticated"`
	Accounts      []geminiAuthAccount `json:"accounts"`
}

func geminiWindowUsedPercent(w *geminiAuthUsageWindow) float64 {
	var used float64
	switch {
	case w.UsedPercent != nil && !math.IsNaN(*w.UsedPercent) && !math.IsInf(*w.UsedPercent, 0):
		used = *w.UsedPercent
	case w.RemainingPercent != nil && !math.IsNaN(*w.RemainingPercent) && !math.IsInf(*w.RemainingPercent, 0):
		used = 100.0 - *w.RemainingPercent
	default:
		return 0
	}
	used = max(0.0, min(100.0, used))
	return math.Round(used*10.0) / 10.0
}

func parseGeminiWindow(label string, w *geminiAuthUsageWindow) *AgentQuotaWindow {
	if w == nil || (w.RemainingPercent == nil && w.UsedPercent == nil) {
		return nil
	}
	var resetsAt *int64
	if ts := strings.TrimSpace(w.ResetsAt); ts != "" {
		if parsedTime, err := time.Parse(time.RFC3339, ts); err == nil {
			sec := parsedTime.Unix()
			resetsAt = &sec
		}
	}
	return &AgentQuotaWindow{
		Label:       label,
		UsedPercent: geminiWindowUsedPercent(w),
		ResetsAt:    resetsAt,
	}
}

// parseGeminiAuthQuotaGroups extracts normalized AgentQuotaGroup entries from
// a Gemini ACP adapter authenticate response.
func parseGeminiAuthQuotaGroups(raw jsontext.Value) ([]AgentQuotaGroup, error) {
	if len(raw) == 0 {
		return nil, nil
	}
	var resp geminiAuthResponse
	if err := json.Unmarshal(raw, &resp); err != nil {
		return nil, fmt.Errorf("parse gemini auth usage: %w", err)
	}
	if resp.Authenticated != nil && !*resp.Authenticated {
		return nil, nil
	}
	groups := make([]AgentQuotaGroup, 0, len(resp.Accounts))
	for i, acc := range resp.Accounts {
		if !acc.Connected || acc.Usage == nil {
			continue
		}
		var windows []AgentQuotaWindow
		if w := parseGeminiWindow("5h", acc.Usage.FiveHour); w != nil {
			windows = append(windows, *w)
		}
		if w := parseGeminiWindow("Weekly", acc.Usage.Weekly); w != nil {
			windows = append(windows, *w)
		}
		if len(windows) == 0 {
			continue
		}
		name := strings.TrimSpace(acc.Email)
		if name == "" {
			name = strings.TrimSpace(acc.ID)
		}
		if name == "" {
			name = "Gemini"
		}
		idSource := strings.TrimSpace(acc.ID)
		if idSource == "" {
			idSource = name
		}
		groups = append(groups, AgentQuotaGroup{
			ID:      slugifyQuotaGroupID(idSource, i),
			Name:    name,
			Windows: windows,
		})
	}
	return groups, nil
}

func fetchGeminiQuota(ctx context.Context, agent *agentProcess, forceRefresh bool) ([]AgentQuotaGroup, error) {
	proc, err := agent.ensureProcess(ctx, false)
	if err != nil {
		return nil, err
	}
	params, err := json.Marshal(&struct {
		StatusOnly   bool `json:"statusOnly"`
		RefreshUsage bool `json:"refreshUsage"`
	}{
		StatusOnly:   true,
		RefreshUsage: forceRefresh,
	})
	if err != nil {
		return nil, err
	}
	reply, err := proc.call(ctx, "authenticate", params)
	if err != nil {
		return nil, err
	}
	if reply.Error != nil {
		return nil, fmt.Errorf("gemini quota error (%d): %s", reply.Error.Code, reply.Error.Message)
	}
	return parseGeminiAuthQuotaGroups(reply.Result)
}
