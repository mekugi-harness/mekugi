package launch

import (
	"testing"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
)

func TestImagePreviewsProbedKittyAndCellSizeInTmux(t *testing.T) {
	t.Setenv("TERM", "tmux-256color")
	t.Setenv("TERM_PROGRAM", "")
	t.Setenv("KITTY_WINDOW_ID", "")
	t.Setenv("WEZTERM_EXECUTABLE", "")
	t.Setenv("WEZTERM_VERSION", "")
	t.Setenv("WT_SESSION", "")
	t.Setenv("TMUX", "/tmp/tmux-1000/default,1,0")
	t.Setenv("TMUX_PANE", "%1")

	var previews imagePreviews
	defer previews.close()
	attachment := (terminalsession.Views{}).NewAttachment(diffrender.DarkTheme)
	scope := terminalsession.SourceContext{Workspace: t.TempDir()}

	// Before probe reply, tmux falls back to NoImages.
	previews.prepare(nil, attachment, scope)
	if attachment.Transcript.ImageProtocol != terminalui.NoImages {
		t.Fatalf("before probe: protocol = %d, want NoImages", attachment.Transcript.ImageProtocol)
	}

	// Feed Kitty probe + CSI 16t replies through the terminal input decoder.
	var dec terminalsession.Decoder
	var replies []string
	now := time.Now()
	for _, b := range []byte("\x1b_Gi=31;OK\x1b\\\x1b[6;36;18t") {
		ev := dec.Feed(b, now)
		if ev.Kind == terminalsession.KeyInput {
			t.Fatalf("terminal reply leaked as key input: %q", ev.Text)
		}
		if ev.Kind == terminalsession.TerminalReplyInput {
			replies = append(replies, ev.Text)
		}
	}
	if len(replies) != 2 {
		t.Fatalf("decoded replies = %q, want 2", replies)
	}
	for _, r := range replies {
		previews.handleReply(r)
	}

	previews.prepare(nil, attachment, scope)
	if attachment.Transcript.ImageProtocol != terminalui.KittyImages {
		t.Fatalf("after probe: protocol = %d, want KittyImages", attachment.Transcript.ImageProtocol)
	}
	if !attachment.Transcript.ImageTmuxPassthrough {
		t.Fatal("expected ImageTmuxPassthrough=true inside tmux")
	}
	if attachment.Transcript.ImageCellWidth != 18 || attachment.Transcript.ImageCellHeight != 36 {
		t.Fatalf("probed cell size = %dx%d, want 18x36", attachment.Transcript.ImageCellWidth, attachment.Transcript.ImageCellHeight)
	}
}
