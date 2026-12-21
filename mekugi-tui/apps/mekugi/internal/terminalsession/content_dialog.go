package terminalsession

// Source: apps/mekugi/internal/router/output_dialog.go:14:40,128:238,265:278@41b4b1af;
// source ownership is supplied by sessionpresentation detail publications.
import (
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/diffrender"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	activitymodel "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/feed"
	activitypresentation "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/presentation"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

// ContentDialog binds admitted feature content to the terminal's dialog controller.
// Retained content arrives as detached, identity-addressed publications.
type ContentDialog struct {
	Dialog
	View          *activityui.View
	ID            sessionpresentation.DetailID
	Revision      uint64
	Output        *sessionpresentation.DetailOutput
	RunRange      *sessionpresentation.RunOutputRange
	Pages         []sessionpresentation.DetailItem
	Processes     bool
	ProcessDetail bool
	process       processPane
	File          *activitypresentation.DetailFile
	Image         *terminalui.ImagePreview // Borrowed from the physical frontend's image cache.
	ImageReady    bool
	imageLine     int
	laidKey       contentDialogKey
	modelVisible  map[string]bool
	targetIndex   map[string]int
}

type contentTargetAction struct {
	link          string
	savedDiffPath string
}

type contentDialogKey struct {
	id           string
	revision     uint64
	width        int
	version      uint64
	retained     bool
	output       bool
	runRange     sessionpresentation.RunOutputRange
	modelVisible bool
	targetIndex  int
	theme        diffrender.Theme
	file         *activitypresentation.DetailFile
	image        *terminalui.ImagePreview
	imageColumns int
	imageRows    int
	imageMessage string
}

// Update applies only detached membership and terminal tab navigation.
func (d *ContentDialog) Update(view sessionpresentation.DetailView) {
	if d.ID != view.ID {
		return
	}
	if view.Processes {
		d.updateProcesses(view)
	}
	d.Pages, d.Processes, d.Revision = view.Pages, view.Processes, view.Revision
	attachments := len(d.Pages) > 0 && d.Pages[len(d.Pages)-1].AttachmentID != ""
	tabs := make([]DialogTab, len(d.Pages))
	for i, item := range d.Pages {
		detail := item.DetailPage
		tab := DialogTab{ID: detail.ID, Name: detail.Verb, Path: detail.Path, Code: detail.Code, Live: detail.Live || detail.Running || item.OutputLive}
		if attachments && (detail.AttachmentID != "" || detail.Kind == "compaction") {
			tab.Name = detail.Label
		} else if attachments {
			tab.Name = "Message"
		}
		if tab.Path == "" && len(detail.Reads) == 1 {
			tab.Path = detail.Reads[0].Path
		}
		if d.Processes {
			tab.Name = pathdisplay.AgentDisplayName(detail.Owner)
		}
		if d.File != nil {
			tab.Name, tab.Exact = "Markdown", true
			if i == 1 || len(d.Pages) == 1 {
				tab.Name = "File"
			}
			tab.Line = d.File.First
		}
		if detail.Prepared == nil {
			delete(d.modelVisible, detail.ID)
		} else if d.modelVisible[detail.ID] {
			tab.ID += "/model"
			tab.Live = false
		}
		tabs[i] = tab
	}
	d.Navigation = "command"
	if attachments {
		d.Navigation = "attachment"
	}
	if d.Processes {
		d.Navigation = "process"
	}
	if d.File != nil {
		d.Navigation = "view"
	}
	d.HideTabs, d.listHeader = d.Processes, d.Processes
	d.SetPages(tabs)
	if d.Output != nil && (len(d.Pages) == 0 || d.Output.Page != d.Pages[d.Page].ID || d.Output.Version != d.Pages[d.Page].OutputVersion) {
		d.Output = nil
	}
}

func (d *ContentDialog) targetActions(detail activitypresentation.DetailPage) []contentTargetAction {
	if d.File != nil || len(detail.Targets) == 0 {
		return nil
	}
	var actions []contentTargetAction
	for _, target := range detail.Targets {
		savedDiffPath := ""
		if target.SavedDiff {
			savedDiffPath = target.Path
		}
		if !target.Preview {
			actions = append(actions, contentTargetAction{savedDiffPath: savedDiffPath})
			continue
		}
		if len(target.Ranges) == 0 {
			actions = append(actions, contentTargetAction{
				link:          activitypresentation.DetailFileLink(target.Path, 0, 0),
				savedDiffPath: savedDiffPath,
			})
			continue
		}
		for _, raw := range target.Ranges {
			first, last, ok := activitypresentation.ParseCommandRange(raw)
			if !ok {
				first, last = 0, 0
			}
			actions = append(actions, contentTargetAction{
				link:          activitypresentation.DetailFileLink(target.Path, first, last),
				savedDiffPath: savedDiffPath,
			})
		}
	}
	return actions
}

func (d *ContentDialog) selectedTargetIndex(pageID string, count int) int {
	if count <= 0 {
		return -1
	}
	idx := d.targetIndex[pageID]
	if idx < 0 || idx >= count {
		return 0
	}
	return idx
}

// Layout renders the current retained snapshot without owning output lifetime.
func (d *ContentDialog) Layout(width int) {
	d.Mention = "output"
	if d.Processes {
		d.layoutProcess(width)
		return
	}
	page := d.Pages[d.Page]
	if page.Lang == "diff" {
		d.Mention = "diff"
	}
	if !d.View.ChildReplySummary {
		page.ReplyDetails = ""
	}
	page.ModelVisible = d.modelVisible[page.ID] && page.Prepared != nil
	d.OutputToggle = ""
	if page.Prepared != nil {
		d.OutputToggle = "Model-visible"
		if page.ModelVisible {
			d.OutputToggle = "Original"
		}
	}
	actions := d.targetActions(page.DetailPage)
	selectedTarget := d.selectedTargetIndex(page.ID, len(actions))
	d.TargetHint = ""
	if d.File != nil {
		if d.File.SavedDiff && d.File.AbsPath != "" {
			d.TargetHint = "d diff"
		}
	} else if selectedTarget >= 0 {
		var hints []string
		if len(actions) > 1 {
			hints = append(hints, "[/] target")
		}
		if actions[selectedTarget].link != "" {
			hints = append(hints, "f open")
		}
		if actions[selectedTarget].savedDiffPath != "" {
			hints = append(hints, "d diff")
		}
		d.TargetHint = strings.Join(hints, " · ")
	}
	key := contentDialogKey{modelVisible: page.ModelVisible, targetIndex: selectedTarget, id: page.ID, revision: page.Revision, width: width, version: page.OutputVersion, retained: page.Retained, theme: d.View.Painter.Theme, file: d.File}
	key.image = d.Image
	key.imageColumns, key.imageRows = d.Image.SizeIn(min(120, width-2), 24, d.View.ImageProtocol, d.View.ImageCellWidth, d.View.ImageCellHeight)
	if d.ImageSource() != (terminalui.ImageSource{}) {
		switch {
		case d.View.ImageProtocol == terminalui.NoImages:
			key.imageMessage = "Image preview unavailable: terminal graphics are unsupported."
		case d.ImageReady && d.Image == nil:
			key.imageMessage = "Image preview unavailable: unreadable, invalid, or exceeds image decoding limits."
		case d.Image == nil:
			key.imageMessage = "Loading image…"
		}
	}
	var output *activitymodel.OutputView
	if d.Output != nil && d.Output.Page == page.ID && d.Output.Version == page.OutputVersion {
		output = &d.Output.View
	}
	key.output = output != nil
	if d.RunRange != nil && !page.ModelVisible {
		key.runRange = *d.RunRange
	}
	if key == d.laidKey {
		if !page.ModelVisible {
			d.Document.Title = d.View.Painter.DialogPageTitle(activityui.Block{Value: page.Value, OutputSnapshot: output}, d.View.Now(), width)
			if page.Prepared != nil {
				d.Document.Title += " · Original"
			}
		}
		return
	}
	if d.File != nil && d.File != d.laidKey.file {
		d.RevealLine(d.File.First)
	}
	if page.LocalRead {
		page.Body = "Loading current file…"
		if output != nil {
			page.Body = "Current file contents"
			if d.Output.Notice != "" {
				page.Kind, page.Body = "error", d.Output.Notice
			}
		}
	}
	document := d.View.Painter.DetailDocument(page.DetailPage, output, d.File, width, selectedTarget)
	if key.runRange.Available {
		for i := range document.Lines {
			line := &document.Lines[i]
			if line.Output && line.Number >= key.runRange.First && line.Number <= key.runRange.Last {
				line.GutterStyle = d.View.Painter.Theme.Accent() + d.View.Painter.Theme.SelectionBackground()
			}
		}
		if key.runRange != d.laidKey.runRange {
			d.RevealOutputLine(key.runRange.First)
		}
	} else if key.runRange.First != 0 {
		document.Lines = append([]terminalui.DialogLine{{Text: "Requested output lines are unavailable.", Wrap: true}}, document.Lines...)
	}
	if d.ImageSource() != (terminalui.ImageSource{}) {
		if d.File != nil {
			document.Text = d.File.Path
		}
		d.imageLine = len(document.Lines)
		if key.imageMessage != "" {
			document.Add(terminalui.DialogLine{Text: key.imageMessage, Wrap: true})
			document.Text += "\n\n" + key.imageMessage
		}
		for range key.imageRows {
			document.Add(terminalui.DialogLine{})
		}
	}
	d.SetDocument(document, width)
	d.laidKey = key
}

// ImageSource keeps file previews separate from transcript entries and binds
// every reopen to its new detail selection within the attachment.
func (d *ContentDialog) ImageSource() terminalui.ImageSource {
	if d.Output != nil && d.Output.InlineImage != "" && d.Page >= 0 && d.Page < len(d.Pages) &&
		d.Output.Page == d.Pages[d.Page].ID && d.Output.Version == d.Pages[d.Page].OutputVersion {
		return terminalui.ImageSource{Inline: &d.Output.InlineImage, Dialog: d.ID.Selection}
	}
	if d.File == nil || d.File.ImagePath == "" {
		return terminalui.ImageSource{}
	}
	return terminalui.ImageSource{Path: d.File.ImagePath, Dialog: d.ID.Selection}
}

// Paint docks content as a sheet in area, or the process view in its panel.
func (d *ContentDialog) Paint(rows []string, area Rect) {
	if d.Processes {
		d.paintProcesses(rows, area, d.processHeader(area.W, area.H))
		return
	}
	bodyWidth := d.Prepare(area.W, area.H)
	if bodyWidth == 0 {
		return
	}
	if d.Selection == nil {
		d.Layout(bodyWidth)
	}
	d.Dialog.Paint(rows, area, &d.View.Painter.Painter)
}

// SheetHeight lays out the current page for a panel width cells wide and
// returns the rows its sheet needs, at most limit.
func (d *ContentDialog) SheetHeight(width, limit int) int {
	bodyWidth := d.Prepare(width, limit)
	if bodyWidth == 0 {
		return limit
	}
	if d.Selection == nil {
		d.Layout(bodyWidth)
	}
	return min(limit, d.fit())
}

// Images places the acquired pixels only inside the current dialog body.
// Frozen text selections cover graphics just as they do in the transcript.
func (d *ContentDialog) Images() terminalui.ImageFrame {
	frame := terminalui.ImageFrame{Protocol: d.View.ImageProtocol, CellWidth: d.View.ImageCellWidth, CellHeight: d.View.ImageCellHeight, TmuxPassthrough: d.View.ImageTmuxPassthrough}
	if d.Image == nil || d.Selection != nil || d.rect.W == 0 || d.laidKey.imageRows == 0 {
		return frame
	}
	row := d.starts[d.imageLine]
	first := max(0, d.top-row)
	y := max(0, row-d.top)
	rows := min(d.laidKey.imageRows-first, d.rows-y)
	if rows > 0 {
		frame.Placements = []terminalui.ImagePlacement{{Image: d.Image, X: d.rect.X + 2, Y: d.rect.Y + d.Chrome() - 1 + y, Columns: d.laidKey.imageColumns, Rows: rows, First: first, TotalRows: d.laidKey.imageRows}}
	}
	return frame
}

// Invalidate discards geometry derived from replaced detached content.
func (d *ContentDialog) Invalidate() { d.laidKey = contentDialogKey{} }

// Key navigates content views without changing the application's page identity.
func (d *ContentDialog) Key(key string) DialogIntent {
	left := key == keyLeft || key == keyLeftApplication
	if left && !d.Typing {
		d.Selection = nil
	}
	if d.Selection == nil && len(d.Pages) > 0 && d.width > 0 {
		d.Layout(d.width + d.bodyInset*2)
	}
	if d.Processes && d.Selection == nil && !d.Typing {
		return d.processKey(key)
	}
	if !d.Typing && d.Selection == nil {
		if d.File != nil && key == "d" && d.File.SavedDiff && d.File.AbsPath != "" {
			return DialogIntent{Action: DialogOpenSavedDiff, Text: d.File.AbsPath}
		}
		if d.File == nil && len(d.Pages) > 0 {
			page := d.Pages[d.Page]
			actions := d.targetActions(page.DetailPage)
			if len(actions) > 0 {
				sel := d.selectedTargetIndex(page.ID, len(actions))
				switch key {
				case "[", "]":
					if len(actions) > 1 {
						if d.targetIndex == nil {
							d.targetIndex = make(map[string]int)
						}
						step := 1
						if key == "[" {
							step = -1
						}
						d.targetIndex[page.ID] = (sel + step + len(actions)) % len(actions)
						d.Invalidate()
						if d.width > 0 {
							d.Layout(d.width + d.bodyInset*2)
						}
					}
					return DialogIntent{}
				case "f":
					if actions[sel].link != "" {
						return DialogIntent{Action: DialogOpenLink, Text: actions[sel].link}
					}
					return DialogIntent{}
				case "d":
					if actions[sel].savedDiffPath != "" {
						return DialogIntent{Action: DialogOpenSavedDiff, Text: actions[sel].savedDiffPath}
					}
					return DialogIntent{}
				}
			}
		}
	}
	if !d.Typing && (key == "o" || !d.EventNav && left && len(d.Pages) > 0 && d.modelVisible[d.Pages[d.Page].ID]) {
		if d.Selection == nil && len(d.Pages) > 0 {
			page := d.Pages[d.Page]
			if page.Prepared != nil {
				if d.modelVisible == nil {
					d.modelVisible = make(map[string]bool)
				}
				d.modelVisible[page.ID] = !d.modelVisible[page.ID]
				d.Update(sessionpresentation.DetailView{ID: d.ID, Revision: d.Revision, Pages: d.Pages, Processes: d.Processes})
				d.Invalidate()
				// Copy and search immediately after toggling use the selected document.
				if d.width > 0 {
					d.Layout(d.width + d.bodyInset*2)
				}
			}
		}
		return DialogIntent{}
	}
	return d.Dialog.Key(key)
}

// Mouse synchronizes selected content before a gesture can freeze its document.
func (d *ContentDialog) Mouse(button, x, y int, release bool) DialogIntent {
	if d.Processes {
		if !d.ProcessDetail {
			return d.processMouse(button, x, y, release)
		}
		body := d.bodyRect()
		switch button &^ 28 {
		case 64, 65:
			if !body.Contains(x, y) {
				return DialogIntent{}
			}
		case 0:
			if y == d.rect.Y && d.process.heading {
				return d.Dialog.Mouse(button, x, y, release)
			}
			if d.Selection == nil && d.rect.Contains(x, y) && y < body.Y+d.rows &&
				!body.Contains(x, y) {
				return DialogIntent{}
			}
		}
	}
	if d.Selection == nil && len(d.Pages) > 0 && d.width > 0 {
		d.Layout(d.width + d.bodyInset*2)
		if button&^28 == 0 && !release {
			d.layoutBody()
		}
	}
	intent := d.Dialog.Mouse(button, x, y, release)
	if d.Processes && !release && button&^28 == 65 {
		d.observeProcessTail()
	}
	return intent
}
