package launch

import (
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotNativeStreamReveal(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const width, height = 94, 17
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"reasoning","id":"thinking"}}`)
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"build","command":"./build","status":"inProgress"}}`)
	started := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Main.Entries) == 2 })
	f.rows(started, width, height)
	f.client.renderer.terminal.Transcript.Expansion = 1

	f.notify("item/reasoning/summaryTextDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"thinking","summaryIndex":0,
		"delta":"Compare the λ parser against known inputs and record the result before shipping MILESTONE. OK 🚀"}`)
	f.notify("item/commandExecution/outputDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"build","delta":"configure\ncompile\npackage\nverify\n"}`)
	live := f.await(func(ev sessionapi.NativeEvent) bool {
		entries := ev.Frame.Main.Entries
		return len(entries) == 2 && strings.HasSuffix(entries[0].Text, "MILESTONE. OK 🚀") &&
			slices.Equal(entries[1].Values[0].Tail, []string{"compile", "package", "verify"})
	})
	liveVersion := live.Frame.Main.Entries[1].Outputs[1]
	capture := func(ev sessionapi.NativeEvent) string {
		return ansi.Strip(strings.Join(f.rows(ev, width, height), "\n"))
	}
	if got := capture(live); strings.Contains(got, "Compare") || strings.Contains(got, "compile") {
		t.Fatalf("a publication advanced the reveal without a frame tick:\n%s", got)
	}
	// Drive the same presentation step as the terminal's frame ticker, without
	// sending any other notification while the buffered text is revealed.
	now := time.Date(2023, 11, 14, 22, 15, 1, 0, time.UTC)
	for i, want := range []string{"compile", "package"} {
		now = now.Add(33 * time.Millisecond)
		if !f.client.advancePresentation(now) {
			t.Fatal("pending stream did not request a paint")
		}
		got := capture(live)
		if !strings.Contains(got, want) || !strings.Contains(got, "Compare the λ parser") ||
			strings.Contains(got, "verify") || strings.Contains(got, "MILESTONE") {
			t.Fatalf("frame %d skipped the live reveal:\n%s", i+1, got)
		}
		name := []string{"first", "second"}[i]
		uisnapshot.Assert(t, "testdata/snapshots/native-stream-reveal-"+name+".txt", got)
	}
	var caughtUp string
	for range 8 {
		now = now.Add(33 * time.Millisecond)
		f.client.advancePresentation(now)
		caughtUp = capture(live)
		if strings.Contains(caughtUp, "verify") && strings.Contains(caughtUp, "🚀") {
			break
		}
	}
	if !strings.Contains(caughtUp, "verify") || !strings.Contains(caughtUp, "🚀") {
		t.Fatalf("the live reveal did not catch up while the notifications were quiet:\n%s", caughtUp)
	}

	f.notify("item/reasoning/summaryTextDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"thinking","summaryIndex":0,"delta":" Unsettled wording."}`)
	f.notify("item/commandExecution/outputDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"build","delta":"unconfirmed output\n"}`)
	f.client.accept(f.await(func(ev sessionapi.NativeEvent) bool {
		return strings.HasSuffix(ev.Frame.Main.Entries[0].Text, "Unsettled wording.") &&
			slices.Contains(ev.Frame.Main.Entries[1].Values[0].Tail, "unconfirmed output")
	}))
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"reasoning","id":"thinking","summary":["Review complete."],"content":[]}}`)
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"build","command":"./build","status":"failed","exitCode":2,
		"aggregatedOutput":"configure\ncompile\npackage\nverify\nfinal diagnostic\n"}}`)
	complete := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Main.Entries[0].ItemComplete && ev.Frame.Main.Entries[1].ItemComplete
	})
	previous := live.Frame.Main.Entries[1]
	if previous.Outputs[1] != liveVersion || previous.Values[0].TailOmitted != 1 ||
		!slices.Equal(previous.Values[0].Tail, []string{"compile", "package", "verify"}) {
		t.Fatal("later output rewrote the previously published command")
	}
	if got := capture(complete); !strings.Contains(got, "Review complete.") ||
		!strings.Contains(got, "final diagnostic") || strings.Contains(got, "unconfirmed") {
		t.Fatalf("completion did not paint authoritative content immediately:\n%s", got)
	}
	f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeEntryDetails, Source: complete.Frame.Main.Entries[1].Seq,
	}})
	page := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.Output != nil
	}).Frame.Details.Output.View
	if !page.Exited || page.Exit != 2 ||
		!slices.Equal(page.Lines, []string{"configure", "compile", "package", "verify", "final diagnostic"}) {
		t.Fatalf("retained detail lost output or exit status: %+v", page)
	}
}

func TestDirectNativeExpansionZeroHidesRunningAndSucceededOutput(t *testing.T) {
	f := newNativeParitySnapshot(t)
	const width, height = 94, 17
	capture := func(ev sessionapi.NativeEvent) string {
		return ansi.Strip(strings.Join(f.rows(ev, width, height), "\n"))
	}

	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"build","command":"./build","status":"inProgress"}}`)
	started := f.await(func(ev sessionapi.NativeEvent) bool { return len(ev.Frame.Main.Entries) == 1 })
	f.rows(started, width, height)

	f.notify("item/commandExecution/outputDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"build","delta":"configure\ncompile\npackage\nverify\n"}`)
	live := f.await(func(ev sessionapi.NativeEvent) bool {
		entries := ev.Frame.Main.Entries
		return len(entries) == 1 && slices.Equal(entries[0].Values[0].Tail, []string{"compile", "package", "verify"})
	})
	got := capture(live)
	if !strings.Contains(got, "Running ./build") {
		t.Fatalf("expected running command row in Expansion == 0:\n%s", got)
	}
	for _, hidden := range []string{"configure", "compile", "package", "verify"} {
		if strings.Contains(got, hidden) {
			t.Fatalf("Expansion == 0 leaked running output %q:\n%s", hidden, got)
		}
	}
	now := time.Date(2023, 11, 14, 22, 15, 1, 0, time.UTC)
	if f.client.advancePresentation(now.Add(33 * time.Millisecond)) {
		t.Fatal("Expansion == 0 scheduled tool output stream reveal animation")
	}

	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"build","command":"./build","status":"completed","exitCode":0,
		"aggregatedOutput":"configure\ncompile\npackage\nverify\n"}}`)
	succeeded := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Main.Entries) == 1 && ev.Frame.Main.Entries[0].ItemComplete
	})
	got = capture(succeeded)
	if !strings.Contains(got, "Ran") || !strings.Contains(got, "./build") {
		t.Fatalf("expected completed command row in Expansion == 0:\n%s", got)
	}
	for _, hidden := range []string{"configure", "compile", "package", "verify"} {
		if strings.Contains(got, hidden) {
			t.Fatalf("Expansion == 0 leaked succeeded output %q:\n%s", hidden, got)
		}
	}

	// Failed commands still show their output once settled.
	f.notify("item/started", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"test","command":"./test","status":"inProgress"}}`)
	f.notify("item/commandExecution/outputDelta", `{"threadId":"thr-main","turnId":"turn-1",
		"itemId":"test","delta":"running suite\n"}`)
	runningTest := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Main.Entries) == 2 && slices.Contains(ev.Frame.Main.Entries[1].Values[0].Tail, "running suite")
	})
	if got := capture(runningTest); strings.Contains(got, "running suite") {
		t.Fatalf("Expansion == 0 leaked running test output:\n%s", got)
	}
	f.notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1",
		"item":{"type":"commandExecution","id":"test","command":"./test","status":"failed","exitCode":1,
		"aggregatedOutput":"running suite\nFAIL: broken\n"}}`)
	failed := f.await(func(ev sessionapi.NativeEvent) bool {
		return len(ev.Frame.Main.Entries) == 2 && ev.Frame.Main.Entries[1].ItemComplete
	})
	if got := capture(failed); !strings.Contains(got, "exit 1") || !strings.Contains(got, "FAIL: broken") {
		t.Fatalf("Expansion == 0 hid failed command output:\n%s", got)
	}

	// Retained output remains available in the output dialog for the succeeded command.
	f.send(sessionapi.NativeOperation{Details: &sessionapi.NativeDetailRequest{
		Kind: sessionapi.NativeEntryDetails, Source: succeeded.Frame.Main.Entries[0].Seq,
	}})
	page := f.await(func(ev sessionapi.NativeEvent) bool {
		return ev.Frame.Details != nil && ev.Frame.Details.Output != nil
	}).Frame.Details.Output.View
	if !page.Exited || page.Exit != 0 ||
		!slices.Equal(page.Lines, []string{"configure", "compile", "package", "verify"}) {
		t.Fatalf("retained detail lost succeeded command output: %+v", page)
	}
}
