package launch

import (
	"bytes"
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestFeatureMetrics(t *testing.T) {
	home := t.TempDir()
	t.Setenv("CODEX_HOME", home)
	now := time.Unix(100*86400+45, 0)
	run := func(code int, args ...string) string {
		t.Helper()
		var out, stderr bytes.Buffer
		if got := runMetrics(append([]string{"features"}, args...), now, &out, &stderr); got != code {
			t.Fatalf("exit %d: %s %s", got, out.String(), stderr.String())
		}
		return strings.Join(strings.Fields(out.String()), " ")
	}
	if !strings.Contains(run(0), "No recorded turns") {
		t.Fatal("expected empty history")
	}
	run(2, "--since", "-1d")
	run(2, "--group-by", "bogus")
	write := func(id string, age int64, thread, model string, cache int) {
		at := now.Unix() - age
		dir := filepath.Join(home, "feature-use", "v1", fmt.Sprint(at/86400))
		if err := os.MkdirAll(dir, 0700); err != nil {
			t.Fatal(err)
		}
		data := fmt.Sprintf(`{"at":%d,"session":"root","thread":%q,"client":"cli","outcome":"completed","native":{"spawns":1},"turn":{"primary":%q,"mcp":{"example":{"policy":1}},"counts":{"scripts":3,"helper.mcat":2,"tool.repair":1,"ui.Badge":4},"models":{%q:{"requests":1,"measured":1,"input":100,"cache_input":%d,"cache_reports":%d,"cached":%d}}}}`, at, thread, model, model, 100*cache, cache, 50*cache)
		if err := os.WriteFile(filepath.Join(dir, id+".json"), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
	}
	write("one", 0, "root", "A", 1)
	write("two", 3600, "child", "B", 0)
	write("resumed", 72*3600, "root", "A", 1)
	write("old", 72*3600+1, "root", "A", 1)
	write("future", -1, "root", "A", 1)
	result := run(0, "--since", "72h")
	for _, want := range []string{"1 families, 1 roots, 1 agents", "spawns 3 1 3", "scripts 9 1 9", "helper.mcat 6 1 6", "tool.repair 3 1 3", "ui.Badge 12 1 12", "agent.completed 1 1 1", "mcp.example.policy 3 1 3", "Cache coverage: 2/3 requests, 50.00%"} {
		if !strings.Contains(result, want) {
			t.Errorf("missing %q in %s", want, result)
		}
	}
	result = run(0, "--since", "7d", "--group-by", "model")
	if !strings.Contains(result, "A: 1 families") || !strings.Contains(result, "3/3 requests") || !strings.Contains(result, "B: 1 families") || !strings.Contains(result, "0/1 requests, cached share unavailable") {
		t.Fatal(result)
	}
	if err := os.WriteFile(filepath.Join(home, "feature-use", "v1", "100", "bad.json"), []byte("{"), 0600); err != nil {
		t.Fatal(err)
	}
	run(1)
}
