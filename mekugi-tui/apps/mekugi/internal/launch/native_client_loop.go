package launch

import (
	"context"
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"slices"
	"strings"
	"sync"
	"syscall"
	"time"

	launchoptions "github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch/options"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/binding"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
	activity "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	changeui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/terminalview"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/composer"
	conversation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/presentation"
	noticepresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/notifications/presentation"
	"golang.org/x/term"
)

// runNativeClient attaches a renderer to server-owned execution. Closing this
// client releases its view without canceling the admitted runtime.
func runNativeClient(ctx context.Context, socket string, routerArgs, args []string, stdin, stdout *os.File, state *reloadState) error {
	reloadNotice := takeReloadNotice()
	launch, err := appServerArgs(expandReasoningShortcuts(args))
	if err != nil {
		return err
	}
	options, err := launchoptions.Parse(routerArgs)
	if err != nil {
		return err
	}
	settings, err := launchoptions.LoadSettings()
	if err != nil {
		return err
	}
	options = options.ResolveFeatures(settings.Features)
	views := terminalsession.Views{ChildReplySummary: options.ChildReplySummary}
	faint, err := terminalui.SupportsFaint(ctx, options.ANSIFaint)
	if err != nil {
		return err
	}
	workspace, err := os.Getwd()
	if err != nil {
		return err
	}
	if socket == "" {
		socket, err = nativeAppServerSocketPath()
		if err != nil {
			return err
		}
	}
	staleNotice, err := ensureNativeServer(ctx, socket)
	if err != nil {
		return err
	}
	profile, _, err := launchoptions.ProfileSelector(args)
	if err != nil {
		return err
	}
	opts := launch.nativeOptions(socket, workspace, routerArgs, args, profile, options)
	connection, err := newDirectNativeConnection(ctx, opts, state.attachment(launch.resume))
	if err != nil {
		return err
	}
	defer connection.Close()
	terminal := views.NewAttachment(diffrender.EnvironmentTheme(os.Getenv("COLORFGBG")))
	terminal.Faint = faint
	c := &nativeClient{connection: connection, renderer: nativeClientRenderer{terminal: terminal, views: views}, ownedImages: make(map[string]bool)}
	if state != nil {
		state.install(ctx, c, connection)
		state.printRemaining(stdout)
		reloadNotice = reloadNotices(reloadNotice, state.warning)
	}
	c.notice = reloadNotices(reloadNotice, staleNotice)
	err = c.run(ctx, stdin, stdout)
	c = c.runtime.active
	if diagnostic := c.event.Frame.Facts.Diagnostics; diagnostic != "" {
		fmt.Fprintln(stdout, textsanitize.Safe(diagnostic, false))
	}
	reloading := c.reload != nil && err == nil
	var side *composer.Editor
	if reloading {
		side = c.editors["side:"+c.reload.Side]
	} else {
		printUnsentDraft(stdout, "", c.editor("main").Text)
	}
	var retained []string
	for identity, editor := range c.runtime.editors {
		if editor != c.editor("main") && editor != side && editor.Text != "" {
			retained = append(retained, "Unsent draft (session "+identity[1]+"):\n"+editor.Text)
		}
	}
	slices.Sort(retained)
	for _, draft := range retained {
		fmt.Fprintln(stdout, textsanitize.Safe(draft, false))
	}
	if c.notice != "" {
		fmt.Fprintln(stdout, textsanitize.Safe(c.notice, false))
	}
	if c.feedback.Text != "" {
		fmt.Fprintln(stdout, textsanitize.Safe(c.feedback.Text, false))
	}
	for _, draft := range c.unknown {
		origin := "session " + draft.Thread
		if draft.Prompt != "" {
			origin += ", prompt " + draft.Prompt
		}
		fmt.Fprintln(stdout, "Submission outcome unknown ("+textsanitize.Safe(origin, false)+"); not automatically resent:\n"+textsanitize.Safe(draft.Text, false))
	}
	if reloading {
		// The server counts this client as a connection until it closes.
		_ = connection.Close()
		fmt.Fprintln(stdout, "Reloading Mekugi…")
		argv := append(appServerResumeArgv(os.Args[0], routerArgs, args), "resume", c.event.Frame.View.Main.ID)
		return &nativeReload{argv: argv, notice: reloadNativeServer(ctx, socket), state: c.reload}
	}
	facts := c.event.Frame.Facts
	return errors.Join(err, writeExitSummary(binding.TokenUsage(facts.Usage), facts.Archived, c.event.Frame.View.Main.ID, appServerResumeArgv(os.Args[0], routerArgs, args), facts.DebugDirectory, stdout, term.IsTerminal(int(stdout.Fd())) && os.Getenv("NO_COLOR") == "" && os.Getenv("TERM") != "dumb"))
}

func reloadNotices(notices ...string) string {
	return strings.Join(slices.DeleteFunc(notices, func(s string) bool { return s == "" }), " · ")
}

type nativeUnknownInput struct {
	composer.Draft
	Thread string
	Prompt string
}

type nativeClientCall struct {
	target     sessionapi.NativeTarget
	operation  sessionapi.NativeOperation
	next       *terminalsession.KeyContinuation
	nextInput  sessionpresentation.Thread
	nextView   sessionpresentation.Thread
	nextEditor conversation.EditorTarget
	after      func(error)
	result     sessionapi.NativeResult
	complete   bool
	hydrated   bool
	unresolved []activity.OutputDemand
	reading    *activity.OutputDemand
	reacquire  bool
	outputLost bool
	err        error
	cancel     context.CancelFunc
	discard    bool

	acceptingCompletion bool
	preferenceWritten   chan struct{}
}

type nativeClient struct {
	dictation              *nativeDictation
	ctx                    context.Context
	workers                sync.WaitGroup
	connection             nativeSessionConnection
	renderer               nativeClientRenderer
	event                  sessionapi.NativeEvent
	editors                map[string]*composer.Editor
	prompts                nativeClientPrompts
	handoff                *nativeEditorHandoff
	secretKey              string
	secrets                map[string]composer.State
	requests               [nativeCallLanes]*nativeClientCall
	calls                  []*nativeClientCall
	runtime                *nativeClientRuntime
	stop                   context.CancelFunc
	closed                 bool
	reconnecting           bool
	ackEffect              uint64
	input                  []nativeClientInput
	selection              *nativeSelectionCapture
	pasteEditor            *composer.Editor
	pasteTarget            conversation.EditorTarget
	pasteSecret            bool
	unknown                []nativeUnknownInput
	notice                 string
	feedback               noticepresentation.Model
	notifications          nativeNotifications
	preferences            terminalsession.PreferenceEncoder
	preferenceState        terminalsession.Preferences
	preferenceReady        bool
	historyRevision        uint64
	completionTarget       conversation.EditorTarget
	completionInput        string
	completionReady        bool
	completionCatalog      uint64
	detailHydrating        bool
	reviewHydrating        bool
	detailNav              transcriptDetailNav
	resumePaging           bool
	localDetails           sessionpresentation.Details
	localDetailID          sessionpresentation.DetailID
	effect                 uint64
	receipt                sessionapi.NativeNoticeReceipt
	receiptEffect          uint64
	links                  markdownLinkChecks
	ownedImages            map[string]bool
	clipboardPending       bool
	restoration            *nativeRestoredEffect
	quit, dirty, hydrating bool
	// reload replaces the process with a fresh launch of Main once quit ends the loop.
	reload      *reloadState
	reloadChild string
}

func (c *nativeClient) editor(key string) *composer.Editor {
	if c.editors == nil {
		c.editors = make(map[string]*composer.Editor)
	}
	if c.editors[key] == nil {
		thread := ""
		if key == "main" {
			thread = c.event.Frame.View.Main.ID
		} else if len(key) > 5 && key[:5] == "side:" {
			thread = key[5:]
		}
		if c.runtime != nil && thread != "" {
			identity := [2]string{c.event.Frame.View.Info.Workspace, thread}
			if c.runtime.editors[identity] == nil {
				c.runtime.editors[identity] = new(composer.Editor)
			}
			c.editors[key] = c.runtime.editors[identity]
		} else {
			c.editors[key] = new(composer.Editor)
		}
	}
	return c.editors[key]
}

func (c *nativeClient) selectedEditor() (*composer.Editor, conversation.EditorTarget) {
	v := c.event.Frame.View
	key := "main"
	target := conversation.EditorTarget{}
	if v.Input.ID != "" && v.Input.ID != v.Main.ID {
		key = "side:" + v.Input.ID
	}
	if p := v.PromptDraft; p.Call != "" || p.Request != "" {
		key = "prompt:" + p.Call + ":" + p.Question + ":" + p.Request
		target.Call, target.Question, target.Request = p.Call, p.Question, p.Request
	}
	editor := c.editor(key)
	if c.secretKey != "" {
		editor = &c.renderer.terminal.Prompts.Secret
	}
	target.Revision = editor.Revision()
	return editor, target
}

func (c *nativeClient) refresh(now time.Time) {
	c.autoOpenPrompts()
	c.refreshView(now)
}

// refreshView reconciles local editors without opening a dock during input.
func (c *nativeClient) refreshView(now time.Time) {
	c.prompts.overlay(&c.event.Frame.View)
	view := c.event.Frame.View
	key := ""
	if q := view.Questions; q.Call != nil && q.Index < len(q.Call.Questions) && q.Call.Questions[q.Index].Secret {
		key = q.Call.ID + ":" + q.Call.Questions[q.Index].ID
	}
	if key != c.secretKey {
		if c.secrets == nil {
			c.secrets = make(map[string]composer.State)
		}
		if c.secretKey != "" {
			c.secrets[c.secretKey] = c.renderer.terminal.Prompts.Secret.Park()
		}
		c.renderer.terminal.Prompts.Secret.Resume(c.secrets[key])
		c.secretKey = key
	}
	editor, target := c.selectedEditor()
	ordinary := c.editor("main")
	if view.Input.ID != "" && view.Input.ID != view.Main.ID {
		ordinary = c.editor("side:" + view.Input.ID)
	}
	draft := conversation.DraftView{Draft: ordinary.Draft.Editable(), Revision: ordinary.Revision()}
	prompt := conversation.PromptDraftView{Call: target.Call, Question: target.Question, Request: target.Request, Revision: target.Revision}
	if c.secretKey == "" {
		prompt.Draft = editor.Draft.Editable()
	}
	frame := c.event.Frame
	if details, ok := c.localDetails.DetailView(c.localDetailID); ok {
		frame.Details = &sessionapi.NativeDetails{View: details}
	}
	if view.Input.ID != view.Main.ID || view.Displayed.ID != view.Main.ID ||
		ordinary.Text != "" || len(ordinary.Images) != 0 || !c.inputAvailable() ||
		c.renderer.terminal.Main.PredictionsDisabled {
		frame.View.Draft.Prediction = ""
	}
	frame.View.Status.ShellMode = view.ReadOnly == sessionpresentation.Editable && !view.Admission.ReadOnly &&
		conversation.ShellDraftMode(ordinary.Text, view.Questions.Call != nil || view.Approvals.Open)
	if menu := frame.View.Menu; menu != nil && menu.Kind == sessionpresentation.MenuCompletion && frame.CompletionTarget != target {
		frame.View.Menu = nil
	}
	if c.notice != "" {
		c.feedback.Set(c.notice, false, now)
		c.notice = ""
	}
	c.feedback.Expire(now)
	if c.feedback.Text != "" {
		frame.View.Status.SetFeedback(sessionpresentation.Label{Text: c.feedback.Text, Alert: c.feedback.Alert}, 0)
	}
	if d := c.dictation; d != nil {
		if c.canDictate() && d.thread == view.Input.ID && d.editor == editor && d.revision == target.Revision && d.attachment == view.Version.Attachment {
			frame.View.Draft.Prediction = ""
			frame.View.Status.SetFeedback(sessionpresentation.Label{Text: d.status()}, 0)
		} else {
			c.cancelDictation()
		}
	}
	if c.reconnecting {
		frame.View.Status.SetFeedback(sessionpresentation.Label{Text: "Reconnecting…"}, 0)
	}
	c.renderer.update(frame, draft, prompt, now)
	c.syncDetailNav(frame)
	c.dirty = true
}

func (c *nativeClient) enqueue(operation sessionapi.NativeOperation, next *terminalsession.KeyContinuation, after func(error)) {
	if operation.Menu != nil && operation.Menu.Thread == "" {
		operation.Menu.Thread = c.event.Frame.View.Input.ID
	}
	var nextEditor conversation.EditorTarget
	if next != nil {
		_, nextEditor = c.selectedEditor()
	}
	if operation.Menu != nil || operation.Reference != nil || operation.Command != nil {
		editor, target := c.selectedEditor()
		operation.Editor = &sessionapi.NativeEditorInput{Target: target}
		if c.secretKey == "" {
			operation.Editor.Draft = editor.Draft.Clone()
		}
	}
	call := &nativeClientCall{target: c.event.Target(), operation: operation, next: next, nextInput: c.event.Frame.View.Input, nextView: c.event.Frame.View.Displayed, nextEditor: nextEditor, after: after}
	if menu := c.event.Frame.View.Menu; menu != nil && menu.Kind == sessionpresentation.MenuCompletion {
		call.acceptingCompletion = operation.Menu != nil && operation.Menu.Kind == sessionpresentation.MenuAccept && operation.Menu.Menu == menu.ID
	}
	if operation.Output != nil {
		call.unresolved = slices.Clone(operation.Output.Demands)
	}
	c.calls = append(c.calls, call)
}

func (c *nativeClient) run(ctx context.Context, stdin, stdout *os.File) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	runtime := &nativeClientRuntime{
		ctx: ctx, active: c, messages: make(chan nativeClientMessage),
		results: make(chan *nativeClientCall, nativeCallLanes),
		editors: make(map[[2]string]*composer.Editor),
	}
	runtime.start(c, stdout)
	c.renderer.terminal.Frame.Images = new(terminalui.ImageFrame)
	defer runtime.close()
	defer runtime.previews.close()
	// Source: apps/mekugi/internal/launch/app_server_ui.go:468:468@42f43ded.
	for {
		suspended := false
		enter := "\x1b[?1049h\x1b[?25l\x1b[?1003;1004;1006;2004h\x1b]10;?\x1b\\\x1b]11;?\x1b\\" + terminalui.ImageCapabilityQueries(os.Getenv)
		err := terminalui.WithRawPane(ctx, stdin, stdout, enter, "\x1b[?2026l\x1b[?1003;1004;1006;2004l\x1b[0m\x1b[?25h\x1b[?1049l", func(keys <-chan byte) (runErr error) {
			suspensions := make(chan os.Signal, 1)
			signal.Notify(suspensions, syscall.SIGTSTP)
			defer signal.Stop(suspensions)
			defer func() {
				if images := c.renderer.terminal.Frame.Images; images != nil {
					_, clearErr := io.WriteString(stdout, images.Clear())
					runErr = errors.Join(runErr, clearErr)
					*images = terminalui.ImageFrame{}
				}
			}()
			tick := time.NewTicker(33 * time.Millisecond)
			defer tick.Stop()
			paint := func(now time.Time) error {
				c.stagePreferences(false)
				c.writeTerminalStatus(now)
				width, height, err := term.GetSize(int(stdout.Fd()))
				if err != nil {
					return err
				}
				if width != c.renderer.terminal.Width || height != c.renderer.terminal.Height {
					c.renderer.terminal.Width, c.renderer.terminal.Height, c.dirty = width, height, true
				}
				// Advance live reveals even while another animation already needs a paint.
				if c.event.Attachment != "" && (c.renderer.terminal.Live.Tick(now) || c.dirty) {
					in := c.renderer.terminal.FrameInput(now, mekugiVersion())
					source := in.SourceContext()
					linkScope := fileLinkScope(in)
					c.links.selectAttachment(linkScope.Attachment)
					runtime.previews.prepare(stdout, c.renderer.terminal, source)
					c.renderer.frame.FileLinks = c.links.known(linkScope)
					c.hydrateDetails()
					painted, err := c.renderer.render(ctx, stdout, now, mekugiVersion())
					if err != nil {
						return err
					}
					if painted.DiffPainted && !c.reviewHydrating {
						if pane, ok := c.renderer.terminal.Auxiliary.(*changeui.Pane); ok {
							if demand := pane.PatchDemand(c.event.Frame.View.Displayed.ID); demand != nil {
								c.reviewHydrating = true
								c.enqueue(sessionapi.NativeOperation{ReviewFile: demand}, nil, func(error) { c.reviewHydrating = false })
							}
						}
					}
					if len(painted.Demands) > 0 && !c.hydrating {
						c.hydrating = true
						c.enqueue(sessionapi.NativeOperation{Output: &sessionapi.NativeOutputDemand{Agent: c.event.Frame.View.Displayed.ID != c.event.Frame.View.Main.ID, Demands: painted.Demands}}, nil, func(error) { c.hydrating = false })
					} else if len(painted.Demands) == 0 {
						if demand := c.renderer.terminal.Main.Resume.PageDemand(); demand.Kind != sessionpresentation.ResumeNoAction && !c.resumePaging {
							c.resumePaging = true
							c.enqueue(sessionapi.NativeOperation{Resume: &demand}, nil, func(error) { c.resumePaging = false })
						}
						if !painted.SelectionRetained && linkScope != source {
							linkScope = source
							c.dirty = true
						} else {
							c.dirty = false
						}
						c.links.request(c.ctx, linkScope, painted.FileLinkDemands)
						runtime.previews.request(runtime.ctx, source, painted.ImageDemands)
						receipt := sessionapi.NativeNoticeReceipt{Claim: c.renderer.frame.Notice, Attachment: painted.Notices.Attachment, Feedback: painted.Notices.Feedback, Composer: painted.Notices.Composer, Content: painted.Notices.Content}
						c.stageReceipt(&receipt)
					}
				}
				return nil
			}
			for !c.quit && c.handoff == nil {
				runtime.schedule()
				select {
				case <-suspensions:
					suspended = true
					return nil
				case <-ctx.Done():
					return ctx.Err()
				case message := <-runtime.messages:
					if err := runtime.deliver(message); err != nil {
						return err
					}
					c = runtime.active
					if c.reconnecting && message.err != nil {
						if err := paint(time.Now()); err != nil {
							return err
						}
					}
				case call := <-runtime.results:
					call.complete = true
				case result := <-c.links.results:
					c.links.finish(result)
					c.dirty = true
				case result := <-runtime.previews.results:
					runtime.previews.finish(result)
					c.dirty = true
				case key, ok := <-keys:
					if !ok {
						return nil
					}
					runtime.decode(key, time.Now())
				case now := <-tick.C:
					runtime.drainKeys(keys, now)
					if c.advancePresentation(now) {
						c.dirty = true
					}
					if c.feedback.Expire(now) {
						c.refresh(now)
					}
					if err := paint(now); err != nil {
						return err
					}
				}
				runtime.settle()
				c.drainInput()
			}
			return nil
		})
		c.notifications.clearTerminalStatus(&c.feedback)
		if suspended && err == nil {
			// Raw mode and terminal signals are restored before stopping. SIGCONT
			// resumes here and the next pane publishes the current live state.
			if err := syscall.Kill(os.Getpid(), syscall.SIGSTOP); err != nil {
				return err
			}
			c.renderer.terminal.Frame.Rows = nil
			c.refresh(time.Now())
			continue
		}
		if c.handoff == nil {
			c.flushNativeView()
			return err
		}
		handoff := c.handoff
		c.handoff = nil
		if err := c.external(ctx, stdin, stdout, handoff, runtime); err != nil {
			if outcome, ok := errors.AsType[*sessionapi.NativeExit](err); ok && outcome.Code == 0 {
				return nil
			}
			return err
		}
		c = runtime.active
		c.refresh(time.Now())
	}
}
