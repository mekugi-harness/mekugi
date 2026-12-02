package launch

import (
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
)

func TestUISnapshotNativeAgentConsecutiveWait(t *testing.T) {
	f := newNativeParitySnapshot(t)
	f.notify("turn/started", `{"threadId":"thr-main","turn":{"id":"interaction","startedAt":1700000090}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"interaction","item":{"type":"collabAgentToolCall","id":"first-wait","tool":"wait","status":"completed","senderThreadId":"thr-main","receiverThreadIds":["worker","contract"],"agentsStates":{"worker":{"status":"completed"},"contract":{"status":"running"}},"observation":{"agentNames":["/root/worker","/root/contract"],"wait":{"mode":"any","wakeReason":"agentsReady","readyThreadIds":["worker"]}},"startedAtMs":1700000091000,"completedAtMs":1700000093000}}`)
	f.notify("item/started", `{"threadId":"thr-main","turnId":"interaction","item":{"type":"collabAgentToolCall","id":"second-wait","tool":"wait","status":"inProgress","senderThreadId":"thr-main","receiverThreadIds":["worker","contract"],"observation":{"agentNames":["/root/worker","/root/contract"],"wait":{"mode":"all","readyThreadIds":["worker"]}},"startedAtMs":1700000095000}}`)
	active := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main != nil && len(ev.Frame.Main.Entries) == 2 &&
			ev.Frame.View.Status.Composer.Wait.Since.Equal(time.Unix(1700000095, 0))
	})
	f.assert("agent-consecutive-wait", active, 92, 12)
}
