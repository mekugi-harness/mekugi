package launch

import (
	"encoding/json/jsontext"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffmodel"
)

func TestUISnapshotNativeAgentDiffStats(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/changes/read"] = func(params jsontext.Value) any {
		if strings.Contains(string(params), "callerCountsOnly") {
			return jsontext.Value(`{"fileCount":2,"totalAdditions":2,"totalDeletions":3,"callers":[{"threadId":"thr-worker","additions":0,"deletions":2},{"threadId":"thr-main","additions":2,"deletions":1}]}`)
		}
		return jsontext.Value(`{"threadId":"thr-main","workspace":"/tmp/ws",
			"changes":[
				{"changeId":"amber1","sequence":1,"threadId":"thr-main","authorThreadId":"thr-main"},
				{"changeId":"amber2","sequence":2,"threadId":"thr-worker","authorThreadId":"thr-worker"}
			],"files":[
				{"path":"main.go","absolutePath":"/tmp/ws/main.go","scope":"workspace","changeIds":["amber1"],
				 "status":"M","unifiedDiff":"@@ -1 +1,2 @@\n-old\n+new\n+more\n","additions":2,"deletions":1},
				{"path":"worker.go","absolutePath":"/tmp/ws/worker.go","scope":"workspace","changeIds":["amber2"],
				 "status":"D","unifiedDiff":"@@ -1,2 +0,0 @@\n-first\n-second\n","deletions":2}
			]}`)
	}
	f.server.mu.Unlock()
	f.conn.refreshSubtree(f.ctx, "thr-main")
	f.conn.requestChanges("thr-main")
	f.conn.requestRosterCounts()
	ev := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Family != nil && ev.Frame.Family.Agents != nil && ev.Frame.Family.Agents.NetCounts != nil &&
			ev.Frame.Family.Agents.LineCounts["/root/worker"] == (diffmodel.Counts{Removed: 2})
	})
	if counts := ev.Frame.Family.Agents.NetCounts; counts == nil || *counts != (diffmodel.Counts{Added: 2, Removed: 3}) {
		t.Fatalf("family net counts = %v", counts)
	}
	f.client.renderer.terminal.Shell.Focus = 3
	f.assert("agent-diff-stats", ev, 110, 16)
}

func TestUISnapshotNativeFamilyRosterActions(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.server.mu.Lock()
	f.server.overrides["thread/subtree/list"] = func(jsontext.Value) any {
		return jsontext.Value(`{"data":[
            {"id":"thr-main","status":{"type":"active"},"extra":{"activity":"Reading 1 file"}},
            {"id":"thr-a","parentThreadId":"thr-main","agentNickname":"parser","status":{"type":"active"},"extra":{"activity":"Spawning tests"}},
            {"id":"thr-b","parentThreadId":"thr-main","agentNickname":"tests","status":{"type":"active"}}
        ]}`)
	}
	f.server.overrides["thread/changes/read"] = func(p jsontext.Value) any {
		if !strings.Contains(string(p), "callerCountsOnly") {
			return jsontext.Value(`{"files":[],"changes":[]}`)
		}
		return jsontext.Value(`{"callers":[
            {"threadId":"thr-a","additions":7,"deletions":2},
            {"threadId":"thr-b","additions":3,"deletions":5}
        ]}`)
	}
	f.server.mu.Unlock()
	f.conn.refreshSubtree(f.ctx, "thr-main")
	f.conn.requestRosterCounts()
	f.notify("thread/activity/updated", `{"rootThreadId":"thr-main","threadId":"thr-b","activity":"Searching the web"}`)
	before := f.await(func(ev sessionapi.NativeEvent) bool {
		p := ev.Frame.Family.Agents
		return len(p.Roster) == 3 && p.Roster[2].Agent.CurrentAction == "Searching the web" && p.LineCounts["/root/tests"].Removed == 5
	})
	f.client.renderer.terminal.Shell.Focus = 3
	rendererRows := func(ev sessionapi.NativeEvent) string {
		rows := f.rows(ev, 112, 27)
		var roster []string
		for _, row := range rows {
			row = ansi.Strip(row)
			for _, label := range []string{"Reading 1 file", "Spawning tests", "Searching the web"} {
				if strings.Contains(row, label) {
					roster = append(roster, row)
					break
				}
			}
		}
		if len(roster) != 3 || !strings.Contains(roster[1], "+7 -2") || !strings.Contains(roster[2], "+3 -5") {
			t.Fatalf("roster actions and captured counts:\n%s", strings.Join(rows, "\n"))
		}
		return strings.Join(roster, "\n")
	}
	prior := rendererRows(before)
	f.notify("hook/completed", `{"threadId":"thr-main","turnId":"turn-1","run":{
        "id":"hk-1","eventName":"PreToolUse","handlerType":"command","executionMode":"sync",
        "sourcePath":"/tmp/ws/hooks/check.sh","status":"completed","startedAt":1700000000,"entries":[]
    }}`)
	after := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Main.Entries) > 0 && ev.Frame.Main.Entries[len(ev.Frame.Main.Entries)-1].Kind == "hook"
	})
	if got := rendererRows(after); got != prior {
		t.Fatalf("hook replaced an action:\n%s\nwant:\n%s", got, prior)
	}
	t.Logf("before and after hook:\n%s", prior)
	f.assert("family-roster-actions", after, 112, 27)
}
