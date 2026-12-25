package acpbridge

import (
	"context"
	"os"
	"path/filepath"
	"testing"
	"time"
)

func TestParseAgyUsageJSON(t *testing.T) {
	raw := []byte(`{
		"status": "SUCCESS",
		"command": {
			"name": "usage",
			"data": {
				"groups": [
					{
						"name": "Gemini Models",
						"buckets": [
							{
								"id": "gemini-weekly",
								"name": "Weekly Limit Remaining",
								"window": "weekly",
								"remaining_fraction": 0.0077,
								"reset_time": "2026-12-29T04:33:32Z"
							},
							{
								"id": "gemini-5h",
								"name": "Five Hour Limit Remaining",
								"window": "5h",
								"remaining_fraction": 1,
								"reset_time": "2026-12-24T20:51:57Z"
							}
						]
					},
					{
						"name": "Claude and GPT models",
						"buckets": [
							{
								"id": "3p-weekly",
								"name": "Weekly Limit Remaining",
								"window": "weekly",
								"remaining_fraction": 0,
								"reset_time": "2026-12-29T14:18:53Z"
							},
							{
								"id": "3p-5h",
								"name": "Five Hour Limit Remaining",
								"window": "5h",
								"disabled": true,
								"remaining_fraction": 1
							}
						]
					}
				]
			}
		}
	}`)

	groups, err := parseAgyUsageJSON(raw)
	if err != nil {
		t.Fatalf("parseAgyUsageJSON failed: %v", err)
	}
	if len(groups) != 2 {
		t.Fatalf("got %d groups, want 2", len(groups))
	}

	g0 := groups[0]
	if g0.ID != "gemini-models" || g0.Name != "Gemini Models" {
		t.Fatalf("group 0 = %+v", g0)
	}
	if len(g0.Windows) != 2 {
		t.Fatalf("group 0 windows = %+v, want 2", g0.Windows)
	}
	if g0.Windows[0].Label != "5h" || g0.Windows[0].UsedPercent != 0 {
		t.Fatalf("group 0 window 0 = %+v, want 5h 0%%", g0.Windows[0])
	}
	if g0.Windows[1].Label != "Weekly" || g0.Windows[1].UsedPercent != 99.2 {
		t.Fatalf("group 0 window 1 = %+v, want Weekly 99.2%%", g0.Windows[1])
	}
	if g0.Windows[1].ResetsAt == nil || *g0.Windows[1].ResetsAt != 1798518812 {
		t.Fatalf("group 0 weekly resetsAt = %v", g0.Windows[1].ResetsAt)
	}

	g1 := groups[1]
	if g1.ID != "claude-and-gpt-models" || len(g1.Windows) != 1 {
		t.Fatalf("group 1 = %+v, want 1 enabled window", g1)
	}
	if g1.Windows[0].Label != "Weekly" || g1.Windows[0].UsedPercent != 100 {
		t.Fatalf("group 1 window 0 = %+v, want Weekly 100%%", g1.Windows[0])
	}
}

func TestGetQuotaStaleWhileRevalidateDoesNotBlock(t *testing.T) {
	dir := t.TempDir()
	gateFile := filepath.Join(dir, "release")
	scriptPath := filepath.Join(dir, "fake-agy.sh")
	script := "#!/bin/sh\n" +
		"while [ ! -f \"" + gateFile + "\" ]; do sleep 0.01; done\n" +
		"printf '%s' '{\"status\":\"SUCCESS\",\"command\":{\"name\":\"usage\",\"data\":{\"groups\":[{\"name\":\"Gemini Models\",\"buckets\":[{\"id\":\"g-5h\",\"name\":\"Five Hour Limit Remaining\",\"window\":\"5h\",\"remaining_fraction\":0.4}]}]}}}'\n"
	if err := os.WriteFile(scriptPath, []byte(script), 0o755); err != nil {
		t.Fatalf("write fake agy script: %v", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	bridge := &Bridge{
		ctx:     ctx,
		cancel:  cancel,
		clients: make(map[*wsClient]struct{}),
	}
	ap := newAgentProcess(bridge, AgentConfig{
		ID:      "agy",
		Label:   "Antigravity",
		Kind:    "agy",
		Command: scriptPath,
	})
	ap.quota = &AgentQuotaSnapshot{
		AgentID: "agy",
		Label:   "Antigravity",
		Kind:    "agy",
		Groups: []AgentQuotaGroup{{
			ID:   "gemini-models",
			Name: "Gemini Models",
			Windows: []AgentQuotaWindow{{
				Label:       "5h",
				UsedPercent: 10,
			}},
		}},
		UpdatedAt: 1000,
	}
	ap.quotaFetchedAt = time.Now().Add(-agentQuotaCacheTTL - time.Second)

	snap, supported, err := ap.getQuota(ctx, false)
	if err != nil || !supported || snap == nil {
		t.Fatalf("getQuota(stale) = (%+v, %v, %v), want cached snapshot", snap, supported, err)
	}
	if snap.Groups[0].Windows[0].UsedPercent != 10 {
		t.Fatalf("stale snapshot usedPercent = %v, want 10", snap.Groups[0].Windows[0].UsedPercent)
	}

	// Release the background refresh and wait for the cache to update.
	if err := os.WriteFile(gateFile, []byte("go"), 0o644); err != nil {
		t.Fatalf("write gate file: %v", err)
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		ap.mu.Lock()
		got := ap.quota.Groups[0].Windows[0].UsedPercent
		fetching := ap.quotaFetching != nil
		ap.mu.Unlock()
		if got == 60 && !fetching {
			return
		}
		time.Sleep(10 * time.Millisecond)
	}
	t.Fatalf("background quota refresh did not update cached snapshot")
}
