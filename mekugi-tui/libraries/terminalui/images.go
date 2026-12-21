package terminalui

import (
	"bytes"
	"encoding/base64"
	"fmt"
	"image"
	_ "image/gif"
	_ "image/jpeg"
	"image/png"
	"io"
	"os"
	"path/filepath"
	"strconv"
	"strings"

	"github.com/charmbracelet/x/ansi"
	"github.com/charmbracelet/x/ansi/kitty"
	"github.com/charmbracelet/x/ansi/sixel"
	"golang.org/x/image/draw"
	_ "golang.org/x/image/webp"
)

// ImageProtocol is a renderer capability, never a session preference.
type ImageProtocol uint8

const (
	NoImages ImageProtocol = iota
	KittyImages
	SixelImages
	KittyFileImages
)

// DetectImages follows stock terminal support and multiplexer fallback.
// Source: codex-rs/tui/src/pets/image_protocol.rs:112:198@0df4aa677.
func DetectImages(getenv func(string) string) ImageProtocol {
	for _, key := range []string{"TMUX", "TMUX_PANE", "ZELLIJ", "ZELLIJ_SESSION_NAME", "ZELLIJ_VERSION"} {
		if getenv(key) != "" {
			return NoImages
		}
	}
	if getenv("KITTY_WINDOW_ID") != "" || getenv("WEZTERM_EXECUTABLE") != "" || getenv("WEZTERM_VERSION") != "" {
		return KittyImages
	}
	term := strings.ToLower(getenv("TERM") + " " + getenv("TERM_PROGRAM"))
	if strings.Contains(strings.ToLower(getenv("TERM_PROGRAM")), "iterm") {
		parts := strings.Split(getenv("TERM_PROGRAM_VERSION"), ".")
		if len(parts) >= 2 {
			major, e1 := strconv.Atoi(parts[0])
			minor, e2 := strconv.Atoi(parts[1])
			if e1 == nil && e2 == nil && (major > 3 || major == 3 && minor >= 6) {
				return KittyFileImages
			}
		}
		return NoImages
	}
	for _, name := range []string{"kitty", "ghostty", "wezterm"} {
		if strings.Contains(term, name) {
			return KittyImages
		}
	}
	for _, name := range []string{"sixel", "mlterm", "foot"} {
		if strings.Contains(term, name) {
			return SixelImages
		}
	}
	if getenv("WT_SESSION") != "" {
		return SixelImages
	}
	return NoImages
}

// InTmux reports whether the process is running inside a tmux pane.
func InTmux(getenv func(string) string) bool {
	return getenv("TMUX") != "" || getenv("TMUX_PANE") != ""
}

const kittyCapabilityProbe = "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\"

// ImageCapabilityQueries returns non-blocking startup queries for cell pixel
// dimensions (CSI 16t) and, when environment detection found no native graphics
// protocol (e.g. inside tmux, zellij, herdr, or an unrecognized terminal), a
// Kitty graphics capability probe.
func ImageCapabilityQueries(getenv func(string) string) string {
	if strings.EqualFold(getenv("TERM"), "dumb") {
		return ""
	}
	var b strings.Builder
	b.WriteString("\x1b[16t")
	if DetectImages(getenv) == NoImages {
		if InTmux(getenv) {
			b.WriteString(wrapTmuxPassthroughSequence(kittyCapabilityProbe))
		} else {
			b.WriteString(kittyCapabilityProbe)
		}
	}
	return b.String()
}

// ParseKittyProbeReply reports whether reply is a positive Kitty graphics
// capability query response (e.g. "\x1b_Gi=31;OK\x1b\\").
func ParseKittyProbeReply(reply string) bool {
	return strings.HasPrefix(reply, "\x1b_G") && strings.Contains(reply, ";OK")
}

// ParseCellSizeReply parses an xterm CSI 16t cell-pixel reply
// ("\x1b[6;<height>;<width>t") and returns (cellWidth, cellHeight, ok).
func ParseCellSizeReply(reply string) (int, int, bool) {
	if !strings.HasPrefix(reply, "\x1b[6;") || !strings.HasSuffix(reply, "t") {
		return 0, 0, false
	}
	parts := strings.Split(reply[4:len(reply)-1], ";")
	if len(parts) != 2 {
		return 0, 0, false
	}
	height, e1 := strconv.Atoi(parts[0])
	width, e2 := strconv.Atoi(parts[1])
	if e1 != nil || e2 != nil || width <= 0 || height <= 0 || width > 256 || height > 512 {
		return 0, 0, false
	}
	return width, height, true
}

func wrapTmuxPassthroughSequence(seq string) string {
	if seq == "" {
		return ""
	}
	return "\x1bPtmux;" + strings.ReplaceAll(seq, "\x1b", "\x1b\x1b") + "\x1b\\"
}

// WrapTmuxKitty wraps each Kitty graphics APC sequence in a tmux DCS
// passthrough envelope so chunked transmissions stay within tmux's buffer.
func WrapTmuxKitty(seq string) string {
	if seq == "" {
		return ""
	}
	var b strings.Builder
	for len(seq) > 0 {
		end := strings.Index(seq, "\x1b\\")
		if end < 0 {
			b.WriteString(wrapTmuxPassthroughSequence(seq))
			break
		}
		chunk := seq[:end+2]
		b.WriteString(wrapTmuxPassthroughSequence(chunk))
		seq = seq[end+2:]
	}
	return b.String()
}

// ImagePreview retains only a bounded thumbnail. Loading belongs to acquisition,
// not painting; unchanged placements need no repeated encoding.
type ImagePreview struct {
	Pixels *image.RGBA
	file   string
}

// PrepareFile acquires iTerm's local PNG transport outside painting. The cache
// retains this file while its placements are usable and closes it on retirement.
func (p *ImagePreview) PrepareFile() error {
	file, err := os.CreateTemp("", "tty-graphics-protocol-*.png")
	if err != nil {
		return err
	}
	err = png.Encode(file, p.Pixels)
	if closeErr := file.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		_ = os.Remove(file.Name())
		return err
	}
	p.file, err = filepath.Abs(file.Name())
	if err != nil {
		_ = os.Remove(file.Name())
	}
	return err
}

func (p *ImagePreview) Close() {
	if p != nil && p.file != "" {
		_ = os.Remove(p.file)
		p.file = ""
	}
}

// ImageSource binds a preview to an immutable published entry, so a later view
// of a replaced file cannot borrow an earlier item's cached pixels.
type ImageSource struct {
	Path            string
	Inline          *string // Immutable base64 data. Cache by identity without hashing the payload.
	Entry, Revision uint64
	Dialog          uint64 // Local file selection, distinct from transcript entries.
	Composer        bool   // Draft attachment preview, distinct from transcript and dialog entries.
}

const (
	ImageInputLimit        = 32 << 20
	previewMaxWidth        = 2048
	previewMaxHeight       = 1536
	defaultKittyCellWidth  = 16
	defaultKittyCellHeight = 32
	maxTranscriptColumns   = 80
	maxTranscriptRows      = 16
	maxSixelWidth          = 1024
	maxSixelHeight         = 768
)

func DecodePreview(r io.Reader) *ImagePreview {
	data, err := io.ReadAll(io.LimitReader(r, ImageInputLimit+1))
	if err != nil || len(data) > ImageInputLimit {
		return nil
	}
	config, _, err := image.DecodeConfig(bytes.NewReader(data))
	if err != nil || config.Width <= 0 || config.Height <= 0 || int64(config.Width)*int64(config.Height) > ImageInputLimit/8 {
		return nil
	}
	pixels, _, err := image.Decode(bytes.NewReader(data))
	if err != nil {
		return nil
	}
	w, h := imageFit(config.Width, config.Height, previewMaxWidth, previewMaxHeight)
	if w == config.Width && h == config.Height {
		if rgba, ok := pixels.(*image.RGBA); ok && rgba.Bounds().Min == (image.Point{}) {
			return &ImagePreview{Pixels: rgba}
		}
		copied := image.NewRGBA(image.Rect(0, 0, w, h))
		draw.Copy(copied, image.Point{}, pixels, pixels.Bounds(), draw.Src, nil)
		return &ImagePreview{Pixels: copied}
	}
	scaled := image.NewRGBA(image.Rect(0, 0, w, h))
	draw.CatmullRom.Scale(scaled, scaled.Bounds(), pixels, pixels.Bounds(), draw.Src, nil)
	return &ImagePreview{Pixels: scaled}
}

// imageFit preserves aspect ratio without upscaling.
func imageFit(w, h, maxW, maxH int) (int, int) {
	if w > maxW {
		h, w = max(1, h*maxW/w), maxW
	}
	if h > maxH {
		w, h = max(1, w*maxH/h), maxH
	}
	return max(1, w), max(1, h)
}

// ImagePlacement uses terminal-cell coordinates, with First naming clipped rows.
type ImagePlacement struct {
	Image                                 *ImagePreview
	X, Y, Columns, Rows, First, TotalRows int
}

func effectiveCellSize(protocol ImageProtocol, cellWidth, cellHeight int) (int, int) {
	if cellWidth > 0 && cellHeight > 0 {
		return cellWidth, cellHeight
	}
	switch protocol {
	case KittyImages, KittyFileImages:
		return defaultKittyCellWidth, defaultKittyCellHeight
	case NoImages:
		return 8, 16
	default:
		return 0, 0
	}
}

func (p *ImagePreview) Size(width int, protocol ImageProtocol, cellWidth, cellHeight int) (int, int) {
	return p.SizeIn(min(maxTranscriptColumns, width-2), maxTranscriptRows, protocol, cellWidth, cellHeight)
}

// SizeIn fits a preview into a bounded cell box using real terminal cell pixel
// dimensions when available.
func (p *ImagePreview) SizeIn(maxColumns, maxRows int, protocol ImageProtocol, cellWidth, cellHeight int) (int, int) {
	if p == nil || p.Pixels == nil || maxColumns <= 0 || maxRows <= 0 || protocol == NoImages {
		return 0, 0
	}
	cellWidth, cellHeight = effectiveCellSize(protocol, cellWidth, cellHeight)
	if cellWidth <= 0 || cellHeight <= 0 {
		return 0, 0
	}
	maxW, maxH := maxColumns*cellWidth, maxRows*cellHeight
	if protocol == SixelImages {
		maxW, maxH = min(maxW, maxSixelWidth), min(maxH, maxSixelHeight)
	}
	w, h := imageFit(p.Pixels.Bounds().Dx(), p.Pixels.Bounds().Dy(), maxW, maxH)
	return min(maxColumns, max(1, (w+cellWidth-1)/cellWidth)), min(maxRows, max(1, (h+cellHeight-1)/cellHeight))
}

// ThumbnailSize fits a preview into a bounded cell box for compact attachment
// thumbnails. NoImages uses a 1:2 cell aspect ratio for Unicode half-block rendering.
func (p *ImagePreview) ThumbnailSize(maxColumns, maxRows int, protocol ImageProtocol, cellWidth, cellHeight int) (int, int) {
	if p == nil || p.Pixels == nil || maxColumns <= 0 || maxRows <= 0 {
		return 0, 0
	}
	cellWidth, cellHeight = effectiveCellSize(protocol, cellWidth, cellHeight)
	if cellWidth <= 0 || cellHeight <= 0 {
		return 0, 0
	}
	maxW, maxH := maxColumns*cellWidth, maxRows*cellHeight
	if protocol == SixelImages {
		maxW, maxH = min(maxW, maxSixelWidth), min(maxH, maxSixelHeight)
	}
	w, h := imageFit(p.Pixels.Bounds().Dx(), p.Pixels.Bounds().Dy(), maxW, maxH)
	cols := min(maxColumns, max(1, (w+cellWidth-1)/cellWidth))
	rows := min(maxRows, max(1, (h+cellHeight-1)/cellHeight))
	return cols, rows
}

// HalfBlocks renders a compact truecolor Unicode half-block ("▀") thumbnail
// for terminals without native image graphics protocols (e.g., tmux, zellij, or
// plain 24-bit terminals). Each cell encodes two vertical pixels.
func (p *ImagePreview) HalfBlocks(columns, rows int) []string {
	if p == nil || p.Pixels == nil || columns <= 0 || rows <= 0 {
		return nil
	}
	scaled := image.NewRGBA(image.Rect(0, 0, columns, rows*2))
	draw.BiLinear.Scale(scaled, scaled.Bounds(), p.Pixels, p.Pixels.Bounds(), draw.Src, nil)
	out := make([]string, rows)
	for row := range rows {
		var b strings.Builder
		var lastFG, lastBG [3]uint8
		hasColor := false
		for col := range columns {
			fg := halfBlockPixel(scaled, col, row*2)
			bg := halfBlockPixel(scaled, col, row*2+1)
			if !hasColor || fg != lastFG {
				fmt.Fprintf(&b, "\x1b[38;2;%d;%d;%dm", fg[0], fg[1], fg[2])
				lastFG = fg
			}
			if !hasColor || bg != lastBG {
				fmt.Fprintf(&b, "\x1b[48;2;%d;%d;%dm", bg[0], bg[1], bg[2])
				lastBG = bg
			}
			hasColor = true
			b.WriteRune('▀')
		}
		b.WriteString(Reset)
		out[row] = b.String()
	}
	return out
}

// halfBlockPixel composites premultiplied RGBA pixels over a dark neutral canvas
// so transparent thumbnails stay legible without dark-alpha artifacts.
func halfBlockPixel(img *image.RGBA, x, y int) [3]uint8 {
	o := img.PixOffset(x, y)
	r, g, b, a := img.Pix[o], img.Pix[o+1], img.Pix[o+2], img.Pix[o+3]
	if a == 255 {
		return [3]uint8{r, g, b}
	}
	inv := 255 - int(a)
	return [3]uint8{
		uint8(min(255, int(r)+(24*inv+127)/255)),
		uint8(min(255, int(g)+(24*inv+127)/255)),
		uint8(min(255, int(b)+(28*inv+127)/255)),
	}
}

func (p ImagePlacement) Encode(protocol ImageProtocol, cellWidth, cellHeight, id int) string {
	if p.Image == nil || p.Rows <= 0 || p.Columns <= 0 || p.TotalRows <= 0 {
		return ""
	}
	pixels := p.Image.Pixels
	if protocol == KittyFileImages {
		if p.Image.file == "" {
			return ""
		}
		top := p.First * pixels.Bounds().Dy() / p.TotalRows
		bottom := (p.First + p.Rows) * pixels.Bounds().Dy() / p.TotalRows
		options := kitty.Options{Action: kitty.TransmitAndPut, Transmission: kitty.File, Format: kitty.PNG, ID: id, Columns: p.Columns, Rows: p.Rows, Y: top, Width: pixels.Bounds().Dx(), Height: bottom - top, Quiet: 2, DoNotMoveCursor: true}
		return ansi.KittyGraphics([]byte(base64.StdEncoding.EncodeToString([]byte(p.Image.file))), options.Options()...)
	}
	cellWidth, cellHeight = effectiveCellSize(protocol, cellWidth, cellHeight)
	if cellWidth <= 0 || cellHeight <= 0 {
		return ""
	}
	w, h := imageFit(pixels.Bounds().Dx(), pixels.Bounds().Dy(), p.Columns*cellWidth, p.TotalRows*cellHeight)
	var scaled *image.RGBA
	if w == pixels.Bounds().Dx() && h == pixels.Bounds().Dy() {
		scaled = pixels
	} else {
		scaled = image.NewRGBA(image.Rect(0, 0, w, h))
		draw.CatmullRom.Scale(scaled, scaled.Bounds(), pixels, pixels.Bounds(), draw.Src, nil)
	}
	top, bottom := min(h, p.First*cellHeight), min(h, (p.First+p.Rows)*cellHeight)
	if protocol == KittyImages {
		top, bottom = p.First*h/p.TotalRows, (p.First+p.Rows)*h/p.TotalRows
	}
	if top >= bottom {
		return ""
	}
	cropped := scaled.SubImage(image.Rect(0, top, w, bottom))
	var b bytes.Buffer
	if protocol == KittyImages {
		err := kitty.EncodeGraphics(&b, cropped, &kitty.Options{Action: kitty.TransmitAndPut, Transmission: kitty.Direct, Format: kitty.PNG, ID: id, Columns: p.Columns, Rows: p.Rows, Quiet: 2, Chunk: true, DoNotMoveCursor: true})
		if err != nil {
			return ""
		}
		return b.String()
	}
	if err := new(sixel.Encoder).Encode(&b, cropped); err != nil {
		return ""
	}
	return ansi.SixelGraphics(0, 1, 0, b.Bytes())
}

func DeleteImage(id int) string {
	options := kitty.Options{Action: kitty.Delete, Delete: kitty.DeleteID, DeleteResources: true, ID: id, Quiet: 2}
	return ansi.KittyGraphics(nil, options.Options()...)
}
