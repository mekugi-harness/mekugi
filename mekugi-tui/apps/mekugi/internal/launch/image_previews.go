package launch

import (
	"context"
	"encoding/base64"
	"os"
	"path/filepath"
	"slices"
	"strings"

	"github.com/creack/pty/v2"
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/terminalsession"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/persistence"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	activityui "github.com/mekugi-harness/mekugi/mekugi-tui/modules/activity/terminalview"
)

type imagePreviewResult struct {
	scope      terminalsession.SourceContext
	generation uint64
	source     terminalui.ImageSource
	preview    *terminalui.ImagePreview
}

// imagePreviews belongs to one physical frontend, shared by live attachments or
// replay seeks. At most one storage/decode job runs. Retirement never joins that
// job on the terminal loop; cancellation releases its eventual result instead.
type imagePreviews struct {
	scope      terminalsession.SourceContext
	generation uint64
	images     map[terminalui.ImageSource]*terminalui.ImagePreview
	order      []terminalui.ImageSource
	protocol   terminalui.ImageProtocol
	probed     terminalui.ImageProtocol
	cellWidth  int
	cellHeight int
	pending    bool
	results    chan imagePreviewResult
	cancel     context.CancelFunc
	ctx        context.Context
	dialog     terminalui.ImageSource
	reading    terminalui.ImageSource
	cancelRead context.CancelFunc
}

func (p *imagePreviews) reset() {
	if p.cancelRead != nil {
		p.cancelRead()
	}
	for _, image := range p.images {
		image.Close()
	}
	p.images, p.order, p.scope = make(map[terminalui.ImageSource]*terminalui.ImagePreview), nil, terminalsession.SourceContext{}
	p.dialog = terminalui.ImageSource{}
	p.generation++
}

func (p *imagePreviews) close() {
	if p.cancel != nil {
		p.cancel()
	}
	p.reset()
}

func (p *imagePreviews) handleReply(reply string) {
	if terminalui.ParseKittyProbeReply(reply) {
		p.probed = terminalui.KittyImages
		return
	}
	if w, h, ok := terminalui.ParseCellSizeReply(reply); ok {
		p.cellWidth, p.cellHeight = w, h
	}
}

func (p *imagePreviews) prepare(stdout *os.File, terminal *terminalsession.Attachment, scope terminalsession.SourceContext) {
	if p.scope != scope || p.images == nil {
		p.reset()
		p.scope = scope
	}
	protocol := terminalui.DetectImages(os.Getenv)
	tmuxPassthrough := false
	if protocol == terminalui.NoImages && p.probed != terminalui.NoImages {
		protocol = p.probed
		tmuxPassthrough = terminalui.InTmux(os.Getenv)
	}
	cellWidth, cellHeight := 0, 0
	if protocol != terminalui.NoImages {
		if size, err := pty.GetsizeFull(stdout); err == nil && size.Cols > 0 && size.Rows > 0 {
			cellWidth, cellHeight = int(size.X)/int(size.Cols), int(size.Y)/int(size.Rows)
		}
		if (cellWidth <= 0 || cellHeight <= 0) && p.cellWidth > 0 && p.cellHeight > 0 {
			cellWidth, cellHeight = p.cellWidth, p.cellHeight
		}
		if protocol == terminalui.SixelImages && (cellWidth <= 0 || cellHeight <= 0) {
			protocol = terminalui.NoImages
		}
	}
	p.protocol = protocol
	for _, target := range []*activityui.View{terminal.Transcript, terminal.Agents} {
		target.ImageProtocol, target.ImageCellWidth, target.ImageCellHeight = protocol, cellWidth, cellHeight
		target.ImageTmuxPassthrough = tmuxPassthrough
		target.ImagePreviews = p.images
	}
	var dialog terminalui.ImageSource
	if terminal.Dialog != nil {
		dialog = terminal.Dialog.ImageSource()
	}
	if dialog != p.dialog {
		if p.reading.Dialog != 0 && p.cancelRead != nil {
			p.cancelRead()
		}
		p.images[p.dialog].Close()
		delete(p.images, p.dialog)
		p.order = slices.DeleteFunc(p.order, func(source terminalui.ImageSource) bool { return source == p.dialog })
		p.dialog = dialog
	}
	if terminal.Dialog != nil {
		terminal.Dialog.Image, terminal.Dialog.ImageReady = p.images[dialog]
	}
}

func (p *imagePreviews) request(ctx context.Context, scope terminalsession.SourceContext, paths []terminalui.ImageSource) {
	if p.scope != scope || p.pending || ctx.Err() != nil {
		return
	}
	if p.results == nil {
		p.results = make(chan imagePreviewResult)
		p.ctx, p.cancel = context.WithCancel(ctx)
	}
	for _, path := range paths {
		if _, ok := p.images[path]; ok {
			continue
		}
		if len(p.order) >= 64 {
			index := slices.IndexFunc(p.order, func(candidate terminalui.ImageSource) bool { return !slices.Contains(paths, candidate) })
			if index < 0 {
				return
			}
			p.images[p.order[index]].Close()
			delete(p.images, p.order[index])
			p.order = slices.Delete(p.order, index, index+1)
		}
		p.pending = true
		results, workerContext, generation, protocol := p.results, p.ctx, p.generation, p.protocol
		readContext, cancelRead := context.WithCancel(workerContext)
		p.reading, p.cancelRead = path, cancelRead
		go func() {
			defer cancelRead()
			result := imagePreviewResult{scope: scope, source: path, generation: generation}
			result.preview = readImagePreview(readContext, scope.Workspace, path)
			if result.preview != nil && protocol == terminalui.KittyFileImages {
				if err := result.preview.PrepareFile(); err != nil {
					result.preview.Close()
					result.preview = nil
				}
			}
			if readContext.Err() != nil {
				result.preview.Close()
				result.preview = nil
			}
			select {
			case results <- result:
			case <-workerContext.Done():
				result.preview.Close()
			}
		}()
		return
	}
}

func readImagePreview(ctx context.Context, workspace string, source terminalui.ImageSource) *terminalui.ImagePreview {
	if ctx.Err() != nil {
		return nil
	}
	if source.Inline != nil {
		return terminalui.DecodePreview(base64.NewDecoder(base64.StdEncoding, strings.NewReader(*source.Inline)))
	}
	target := source.Path
	if strings.Contains(target, "://") || strings.HasPrefix(target, "data:") {
		return nil
	}
	if !filepath.IsAbs(target) {
		target = filepath.Join(workspace, target)
	}
	if !filepath.IsAbs(target) {
		return nil
	}
	// Live file links and composer attachments follow symlinks. OpenRetained
	// validates the resolved descriptor and rejects special files.
	if source.Dialog != 0 || source.Composer {
		target, _ = filepath.EvalSymlinks(target)
	}
	if target == "" || ctx.Err() != nil {
		return nil
	}
	file, err := persistence.OpenRetained(target, terminalui.ImageInputLimit)
	if err != nil {
		return nil
	}
	defer file.Close()
	stop := context.AfterFunc(ctx, func() { _ = file.Close() })
	defer stop()
	return terminalui.DecodePreview(file)
}

func (p *imagePreviews) finish(result imagePreviewResult) {
	p.pending = false
	p.cancelRead, p.reading = nil, terminalui.ImageSource{}
	if result.scope != p.scope || result.generation != p.generation || result.source.Dialog != 0 && result.source != p.dialog {
		result.preview.Close()
		return
	}
	p.images[result.source] = result.preview
	p.order = append(p.order, result.source)
}
