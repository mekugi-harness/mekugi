package launch

import (
	json "encoding/json/v2"
	"errors"
	"flag"
	"fmt"
	"io"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
	"text/tabwriter"
	"time"
)

// Private v1 records from codex-core/session/feature_history. Never open a
// rollout or start a daemon, including when there is no history yet.
type featureSnapshot struct {
	At      int64             `json:"at"`
	Session string            `json:"session"`
	Thread  string            `json:"thread"`
	Client  string            `json:"client"`
	Outcome string            `json:"outcome"`
	Native  map[string]uint64 `json:"native"`
	Turn    struct {
		Counts  map[string]uint64            `json:"counts"`
		MCP     map[string]map[string]uint64 `json:"mcp"`
		Models  map[string]map[string]uint64 `json:"models"`
		Primary string                       `json:"primary"`
	} `json:"turn"`
}

func runMetrics(args []string, now time.Time, out, stderr io.Writer) int {
	flags := flag.NewFlagSet("metrics features", flag.ContinueOnError)
	flags.SetOutput(stderr)
	since := flags.String("since", "72h", "look back a duration, e.g. 12h or 7d")
	group := flags.String("group-by", "", "split by model")
	flags.Usage = func() { fmt.Fprintln(stderr, "Usage: mekugi metrics features [--since 72h] [--group-by model]") }
	if len(args) == 0 || args[0] != "features" {
		flags.Usage()
		return 2
	}
	if err := flags.Parse(args[1:]); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	duration, err := time.ParseDuration(*since)
	if days, ok := strings.CutSuffix(*since, "d"); ok {
		n, parseErr := strconv.ParseUint(days, 10, 32)
		if parseErr == nil {
			duration, err = time.ParseDuration(fmt.Sprintf("%dh", n*24))
		}
	}
	if err != nil || duration < time.Second || flags.NArg() != 0 || (*group != "" && *group != "model") {
		flags.Usage()
		return 2
	}
	home := os.Getenv("CODEX_HOME")
	if home == "" {
		user, err := os.UserHomeDir()
		if err != nil {
			fmt.Fprintln(stderr, err)
			return 1
		}
		home = filepath.Join(user, ".codex")
	}
	start := now.Add(-duration).Unix()
	reports, err := readFeatures(filepath.Join(home, "feature-use", "v1"), start, now.Unix(), *group)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi metrics:", err)
		return 1
	}
	if len(reports) == 0 {
		fmt.Fprintln(out, "No recorded turns in this window.")
		return 0
	}
	fmt.Fprintf(out, "Feature use since %s (settled turns)\n", time.Unix(start, 0).UTC().Format(time.RFC3339))
	for _, name := range slices.Sorted(maps.Keys(reports)) {
		reports[name].print(out, name)
	}
	return 0
}

type featureReport struct {
	families, roots, agents map[string]bool
	// Per-family counts retain the adoption denominator and concentration.
	totals map[string]map[string]uint64
}

func (r *featureReport) add(session, name string, n uint64) {
	if n == 0 {
		return
	}
	if r.totals[name] == nil {
		r.totals[name] = make(map[string]uint64)
	}
	r.totals[name][session] += n
}

func (r *featureReport) print(out io.Writer, name string) {
	fmt.Fprintf(out, "\n%s: %d families, %d roots, %d agents\n", name, len(r.families), len(r.roots), len(r.agents))
	w := tabwriter.NewWriter(out, 0, 0, 2, ' ', 0)
	fmt.Fprintln(w, "Metric\tTotal\tFamilies\tTop family")
	sums := make(map[string]uint64)
	for _, key := range slices.Sorted(maps.Keys(r.totals)) {
		counts := r.totals[key]
		var peak uint64
		for _, v := range counts {
			sums[key] += v
			peak = max(peak, v)
		}
		fmt.Fprintf(w, "%s\t%d\t%d\t%d\n", key, sums[key], len(counts), peak)
	}
	_ = w.Flush()
	fmt.Fprintf(out, "Cache coverage: %d/%d requests", sums["cache_reports"], sums["requests"])
	if input := sums["cache_input"]; input != 0 {
		fmt.Fprintf(out, ", %.2f%% of reported input cached", 100*float64(sums["cached"])/float64(input))
	} else {
		fmt.Fprint(out, ", cached share unavailable")
	}
	fmt.Fprintln(out)
}

type featureReports map[string]*featureReport

func (reports featureReports) record(s *featureSnapshot, group string) {
	report := func(model string) *featureReport {
		if group == "" {
			model = "All models"
		} else if model == "" {
			model = "unknown"
		}
		r := reports[model]
		if r == nil {
			r = &featureReport{make(map[string]bool), make(map[string]bool), make(map[string]bool), make(map[string]map[string]uint64)}
			reports[model] = r
		}
		r.families[s.Session] = true
		if s.Thread == s.Session {
			r.roots[s.Thread] = true
		} else {
			r.agents[s.Thread] = true
		}
		return r
	}
	r := report(s.Turn.Primary)
	role := "agent"
	if s.Thread == s.Session {
		role = "root"
		r.add(s.Session, "client."+s.Client+".turns", 1)
	}
	r.add(s.Session, "turns", 1)
	r.add(s.Session, role+"."+s.Outcome, 1)
	for _, counts := range []map[string]uint64{s.Native, s.Turn.Counts} {
		for key, n := range counts {
			r.add(s.Session, key, n)
		}
	}
	for server, outcomes := range s.Turn.MCP {
		for outcome, n := range outcomes {
			r.add(s.Session, "mcp."+server+".calls", n)
			if outcome != "ok" {
				r.add(s.Session, "mcp."+server+".failed", n)
				r.add(s.Session, "mcp."+server+"."+outcome, n)
			}
		}
	}
	for model, usage := range s.Turn.Models {
		target := report(model)
		for key, n := range usage {
			target.add(s.Session, key, n)
		}
		target.add(s.Session, role+".input", usage["input"])
		target.add(s.Session, role+".output", usage["output"])
		if usage["cache_input"] >= usage["cached"] {
			target.add(s.Session, "reportedUncached", usage["cache_input"]-usage["cached"])
		}
	}
}

func readFeatures(dir string, start, end int64, group string) (featureReports, error) {
	reports := make(featureReports)
	days, err := os.ReadDir(dir)
	if errors.Is(err, os.ErrNotExist) {
		return reports, nil
	}
	if err != nil {
		return nil, err
	}
	for _, day := range days {
		d, err := strconv.ParseInt(day.Name(), 10, 64)
		if err != nil || !day.IsDir() || d < start/86400 || d > end/86400 {
			continue
		}
		folder := filepath.Join(dir, day.Name())
		entries, err := os.ReadDir(folder)
		if err != nil {
			return nil, err
		}
		for _, entry := range entries {
			if !entry.Type().IsRegular() || filepath.Ext(entry.Name()) != ".json" {
				continue
			}
			path := filepath.Join(folder, entry.Name())
			data, err := os.ReadFile(path)
			if err != nil {
				return nil, err
			}
			var s featureSnapshot
			if json.Unmarshal(data, &s) != nil || s.Session == "" || s.Thread == "" || s.At/86400 != d || s.Outcome == "" {
				return nil, fmt.Errorf("invalid feature snapshot: %s", path)
			}
			if s.At >= start && s.At <= end {
				reports.record(&s, group)
			}
		}
	}
	return reports, nil
}
