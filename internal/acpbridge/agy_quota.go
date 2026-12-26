package acpbridge

import (
	"bytes"
	"context"
	json "encoding/json/v2"
	"fmt"
	"math"
	"os/exec"
	"slices"
	"strings"
	"time"
)

const (
	agentQuotaCacheTTL        = 2 * time.Minute
	agentQuotaTurnRefreshMin  = 30 * time.Second
	agentQuotaFetchTimeout    = 30 * time.Second
)

// AgentQuotaWindow represents a single rate-limit window (e.g. 5h or Weekly).
type AgentQuotaWindow struct {
	Label       string  `json:"label"`
	UsedPercent float64 `json:"usedPercent"`
	ResetsAt    *int64  `json:"resetsAt,omitempty"`
}

// AgentQuotaGroup represents a model group's quota windows (e.g. Gemini Models).
type AgentQuotaGroup struct {
	ID      string             `json:"id"`
	Name    string             `json:"name"`
	Windows []AgentQuotaWindow `json:"windows"`
}

// AgentQuotaSnapshot is the bridge payload for a single agent's quota limits.
type AgentQuotaSnapshot struct {
	AgentID   string            `json:"agentId"`
	Label     string            `json:"label"`
	Kind      string            `json:"kind"`
	Groups    []AgentQuotaGroup `json:"groups"`
	UpdatedAt int64             `json:"updatedAt"`
}

type agyUsageCLIOutput struct {
	Status  string `json:"status"`
	Command struct {
		Name string `json:"name"`
		Data struct {
			Groups []struct {
				Name    string `json:"name"`
				Buckets []struct {
					ID                string  `json:"id"`
					Name              string  `json:"name"`
					Window            string  `json:"window"`
					Disabled          bool    `json:"disabled"`
					RemainingFraction float64 `json:"remaining_fraction"`
					ResetTime         string  `json:"reset_time"`
				} `json:"buckets"`
			} `json:"groups"`
		} `json:"data"`
	} `json:"command"`
}

func agyQuotaWindowOrder(window string) int {
	switch strings.ToLower(strings.TrimSpace(window)) {
	case "5h":
		return 0
	case "weekly":
		return 1
	default:
		return 2
	}
}

func agyQuotaWindowLabel(window, fallback string) string {
	switch strings.ToLower(strings.TrimSpace(window)) {
	case "5h":
		return "5h"
	case "weekly":
		return "Weekly"
	default:
		if trimmed := strings.TrimSpace(window); trimmed != "" {
			return trimmed
		}
		return strings.TrimSpace(fallback)
	}
}

func slugifyQuotaGroupID(name string, index int) string {
	var b strings.Builder
	prevDash := false
	for _, r := range strings.ToLower(strings.TrimSpace(name)) {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') {
			b.WriteRune(r)
			prevDash = false
		} else if !prevDash && b.Len() > 0 {
			b.WriteByte('-')
			prevDash = true
		}
	}
	id := strings.Trim(b.String(), "-")
	if id == "" {
		return fmt.Sprintf("group-%d", index)
	}
	return id
}

// parseAgyUsageJSON parses the JSON output of "agy usage --json" into
// normalized quota groups sorted with 5h before Weekly.
func parseAgyUsageJSON(raw []byte) ([]AgentQuotaGroup, error) {
	trimmed := bytes.TrimSpace(raw)
	if len(trimmed) == 0 {
		return nil, fmt.Errorf("empty agy usage output")
	}
	var parsed agyUsageCLIOutput
	if err := json.Unmarshal(trimmed, &parsed); err != nil {
		return nil, fmt.Errorf("parse agy usage json: %w", err)
	}
	groups := make([]AgentQuotaGroup, 0, len(parsed.Command.Data.Groups))
	for i, grp := range parsed.Command.Data.Groups {
		type orderedWindow struct {
			order int
			win   AgentQuotaWindow
		}
		collected := make([]orderedWindow, 0, len(grp.Buckets))
		for _, bucket := range grp.Buckets {
			if bucket.Disabled {
				continue
			}
			rem := bucket.RemainingFraction
			if math.IsNaN(rem) || math.IsInf(rem, 0) {
				rem = 0
			}
			rem = max(0.0, min(1.0, rem))
			usedPct := math.Round((1.0-rem)*1000.0) / 10.0
			var resetsAt *int64
			if ts := strings.TrimSpace(bucket.ResetTime); ts != "" {
				if parsedTime, err := time.Parse(time.RFC3339, ts); err == nil {
					sec := parsedTime.Unix()
					resetsAt = &sec
				}
			}
			label := agyQuotaWindowLabel(bucket.Window, bucket.Name)
			if label == "" {
				continue
			}
			collected = append(collected, orderedWindow{
				order: agyQuotaWindowOrder(bucket.Window),
				win: AgentQuotaWindow{
					Label:       label,
					UsedPercent: usedPct,
					ResetsAt:    resetsAt,
				},
			})
		}
		if len(collected) == 0 {
			continue
		}
		slices.SortStableFunc(collected, func(a, b orderedWindow) int {
			return a.order - b.order
		})
		windows := make([]AgentQuotaWindow, len(collected))
		for j, item := range collected {
			windows[j] = item.win
		}
		groups = append(groups, AgentQuotaGroup{
			ID:      slugifyQuotaGroupID(grp.Name, i),
			Name:    strings.TrimSpace(grp.Name),
			Windows: windows,
		})
	}
	return groups, nil
}

func fetchAgyQuota(ctx context.Context, cfg AgentConfig) ([]AgentQuotaGroup, error) {
	command := strings.TrimSpace(cfg.Command)
	if command == "" {
		command = "agy"
	}
	cmd := exec.CommandContext(ctx, command, "usage", "--json")
	if cfg.DefaultCwd != "" {
		cmd.Dir = cfg.DefaultCwd
	}
	out, err := cmd.Output()
	if err != nil {
		return nil, fmt.Errorf("run %s usage --json: %w", command, err)
	}
	return parseAgyUsageJSON(out)
}

func (a *agentProcess) getQuota(ctx context.Context, forceRefresh bool) (*AgentQuotaSnapshot, bool, error) {
	adapter := adapterForKind(a.cfg.Kind)
	if !adapter.SupportsQuota() {
		return nil, false, nil
	}

	for {
		a.mu.Lock()
		if a.closed {
			a.mu.Unlock()
			return nil, true, fmt.Errorf("acp bridge is closed")
		}
		if !forceRefresh && a.quota != nil {
			snap := cloneQuotaSnapshot(a.quota)
			shouldRefresh := time.Since(a.quotaFetchedAt) >= agentQuotaCacheTTL && a.quotaFetching == nil
			a.mu.Unlock()
			if shouldRefresh {
				go func() {
					_, _, _ = a.getQuota(a.bridge.ctx, true)
				}()
			}
			return snap, true, nil
		}
		if a.quotaFetching != nil {
			ch := a.quotaFetching
			a.mu.Unlock()
			select {
			case <-ch:
				forceRefresh = false
				continue
			case <-ctx.Done():
				return nil, true, ctx.Err()
			}
		}
		ch := make(chan struct{})
		a.quotaFetching = ch
		a.mu.Unlock()

		fetchCtx, cancel := context.WithTimeout(a.bridge.ctx, agentQuotaFetchTimeout)
		groups, err := adapter.FetchQuota(fetchCtx, a, forceRefresh)
		cancel()

		a.mu.Lock()
		a.quotaFetching = nil
		close(ch)
		if err != nil {
			cached := cloneQuotaSnapshot(a.quota)
			a.mu.Unlock()
			if cached != nil {
				return cached, true, nil
			}
			return nil, true, err
		}
		changed := len(groups) > 0 || a.quota != nil
		snap := a.setQuotaLocked(groups)
		a.mu.Unlock()

		if changed {
			a.bridge.broadcast("bridge/agent/usage", snap)
		}
		if len(groups) == 0 {
			return nil, true, nil
		}
		return snap, true, nil
	}
}

// An empty snapshot clears subscribers' usage but is not a cache hit.
func (a *agentProcess) setQuotaLocked(groups []AgentQuotaGroup) *AgentQuotaSnapshot {
	a.quotaFetchedAt = time.Now()
	snap := &AgentQuotaSnapshot{
		AgentID:   a.cfg.ID,
		Label:     a.cfg.Label,
		Kind:      a.cfg.Kind,
		Groups:    groups,
		UpdatedAt: a.quotaFetchedAt.UnixMilli(),
	}
	if len(groups) == 0 {
		a.quota = nil
	} else {
		a.quota = cloneQuotaSnapshot(snap)
	}
	return snap
}

func (a *agentProcess) refreshQuotaAsync() {
	if !adapterForKind(a.cfg.Kind).SupportsQuota() {
		return
	}
	a.mu.Lock()
	if a.closed || a.quotaFetching != nil || (!a.quotaFetchedAt.IsZero() && time.Since(a.quotaFetchedAt) < agentQuotaTurnRefreshMin) {
		a.mu.Unlock()
		return
	}
	a.mu.Unlock()

	go func() {
		_, _, _ = a.getQuota(a.bridge.ctx, true)
	}()
}

func cloneQuotaSnapshot(in *AgentQuotaSnapshot) *AgentQuotaSnapshot {
	if in == nil {
		return nil
	}
	out := *in
	if len(in.Groups) > 0 {
		out.Groups = make([]AgentQuotaGroup, len(in.Groups))
		for i, grp := range in.Groups {
			g := grp
			if len(grp.Windows) > 0 {
				g.Windows = make([]AgentQuotaWindow, len(grp.Windows))
				for j, w := range grp.Windows {
					wc := w
					if w.ResetsAt != nil {
						v := *w.ResetsAt
						wc.ResetsAt = &v
					}
					g.Windows[j] = wc
				}
			}
			out.Groups[i] = g
		}
	}
	return &out
}
