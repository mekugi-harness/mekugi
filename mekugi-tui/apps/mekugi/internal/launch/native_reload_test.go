package launch

import (
	"context"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
)

func TestReloadRestartsAppServerOnlyWhenIdleWithinDeadline(t *testing.T) {
	start := func(t *testing.T, cfg lifecycleFixtureConfig) (*lifecycleHarness, context.Context) {
		t.Helper()
		h := newLifecycleHarness(t, false)
		h.writeConfig(cfg)
		ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
		t.Cleanup(cancel)
		if _, err := ensureNativeServerWithNotice(ctx, h.socket); err != nil {
			t.Fatal(err)
		}
		return h, ctx
	}

	t.Run("idle within deadline", func(t *testing.T) {
		h, ctx := start(t, lifecycleFixtureConfig{InitialTurns: 1, BusyStatusProbes: 2})
		began := time.Now()
		if notice := reloadNativeServer(ctx, h.socket); notice != "" {
			t.Fatalf("full reload notice = %q, want none", notice)
		}
		if waited := time.Since(began); waited < reloadIdlePollInterval {
			t.Fatalf("restarted after %s without waiting for the busy server", waited)
		}
		if receipts := h.readReceipts(); len(receipts) != 2 || receipts[1].PID == receipts[0].PID {
			t.Fatalf("app-server was not restarted once: %+v", receipts)
		}
	})

	t.Run("busy past deadline", func(t *testing.T) {
		h, ctx := start(t, lifecycleFixtureConfig{InitialTurns: 1})
		began := time.Now()
		notice := reloadNativeServer(ctx, h.socket)
		if want := "Reloaded the UI only; app-server stayed busy (0 connection(s), 1 running turn(s))"; notice != want {
			t.Fatalf("notice = %q, want %q", notice, want)
		}
		if waited := time.Since(began); waited < reloadIdleDeadline {
			t.Fatalf("gave up after %s, before the %s deadline", waited, reloadIdleDeadline)
		}
		if receipts := h.readReceipts(); len(receipts) != 1 {
			t.Fatalf("busy app-server was restarted: %+v", receipts)
		}
	})

	t.Run("external server", func(t *testing.T) {
		h, ctx := start(t, lifecycleFixtureConfig{ForceExternal: true})
		if notice := reloadNativeServer(ctx, h.socket); !strings.Contains(notice, "external app-server keeps running") {
			t.Fatalf("notice = %q, want external reminder", notice)
		}
		if receipts := h.readReceipts(); len(receipts) != 1 {
			t.Fatalf("external app-server was restarted: %+v", receipts)
		}
	})

	t.Run("stopped server", func(t *testing.T) {
		h := newLifecycleHarness(t, false)
		if notice := reloadNativeServer(t.Context(), h.socket); notice != "" {
			t.Fatalf("notice = %q, want none", notice)
		}
		if receipts := h.readReceipts(); len(receipts) != 0 {
			t.Fatalf("reload started an app-server itself: %+v", receipts)
		}
	})
}

func TestReloadCommandEndsTheTerminalForReloadOnlyWithAThread(t *testing.T) {
	ctx, cancel := context.WithTimeout(t.Context(), 5*time.Second)
	defer cancel()
	socket := filepath.Join(shortTempDir(t), "native.sock")
	startMockNativeAppServer(t, socket)
	conn, err := openDirectNativeConnection(ctx, socket, "/tmp/ws", nil, nil, "", "")
	if err != nil {
		t.Fatal(err)
	}
	defer conn.Close()
	views := terminalsession.Views{}
	terminal := views.NewAttachment(diffrender.DarkTheme)
	t.Cleanup(func() { _ = terminal.Diff.Close() })
	client := &nativeClient{connection: conn, renderer: nativeClientRenderer{terminal: terminal, views: views}}
	submit := func(text string) {
		t.Helper()
		client.editor("main").InsertText(text)
		client.composer(terminalsession.ComposerInput{Command: sessionpresentation.ComposerIntent{Operation: sessionpresentation.SubmitComposer}})
	}

	submit("/reload")
	if client.quit || client.reload != nil {
		t.Fatalf("reload without a thread ended the terminal: quit=%v reload=%v", client.quit, client.reload != nil)
	}

	client.accept(awaitDirectEvent(t, conn, func(event sessionapi.NativeEvent) bool { return event.Frame.View.Main.ID != "" }))
	client.editor("main").Take()
	submit("/reload")
	if !client.quit || client.reload == nil || client.editor("main").Text != "" {
		t.Fatalf("reload with a thread: quit=%v reload=%v draft=%q", client.quit, client.reload != nil, client.editor("main").Text)
	}
}

func TestReloadNoticeIsConsumedOnce(t *testing.T) {
	t.Setenv(reloadNoticeEnv, "Reloaded the UI only")
	if got := takeReloadNotice(); got != "Reloaded the UI only" {
		t.Fatalf("notice = %q", got)
	}
	if _, ok := os.LookupEnv(reloadNoticeEnv); ok {
		t.Fatal("reload notice stayed in the environment")
	}
}

func TestReloadExecFailureNamesTheResumeCommand(t *testing.T) {
	reload := &nativeReload{argv: []string{filepath.Join(t.TempDir(), "missing-mekugi"), "codex", "resume", "thr-1"}}
	err := reload.exec(os.Stdout)
	if err == nil || !strings.Contains(err.Error(), "missing-mekugi codex resume thr-1") {
		t.Fatalf("exec error = %v, want the resume command", err)
	}
}
