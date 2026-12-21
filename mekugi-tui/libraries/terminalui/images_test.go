package terminalui

import (
	"bytes"
	"encoding/base64"
	"encoding/binary"
	"hash/crc32"
	"image"
	"image/color"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/charmbracelet/x/ansi/sixel"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestImagePreviewProtocolsAndClipping(t *testing.T) {
	pixels := image.NewRGBA(image.Rect(0, 0, 320, 160))
	for y := range 160 {
		for x := range 320 {
			pixels.Set(x, y, color.RGBA{uint8(x), uint8(y), 100, 255})
		}
	}
	var input bytes.Buffer
	if err := png.Encode(&input, pixels); err != nil {
		t.Fatal(err)
	}
	preview := DecodePreview(&input)
	if preview == nil {
		t.Fatal("valid PNG refused")
	}
	for _, protocol := range []ImageProtocol{KittyImages, SixelImages} {
		columns, rows := preview.Size(40, protocol, 8, 16)
		p := ImagePlacement{Image: preview, Columns: columns, Rows: rows - 1, TotalRows: rows, First: 1}
		encoded := p.Encode(protocol, 8, 16, 42)
		var decoded image.Image
		var err error
		if protocol == KittyImages {
			var data strings.Builder
			for _, chunk := range strings.Split(encoded, "\x1b_G")[1:] {
				_, payload, _ := strings.Cut(chunk, ";")
				payload, _, _ = strings.Cut(payload, "\x1b\\")
				data.WriteString(payload)
			}
			raw, e := base64.StdEncoding.DecodeString(data.String())
			if e != nil {
				t.Fatal(e)
			}
			decoded, err = png.Decode(bytes.NewReader(raw))
		} else {
			_, payload, _ := strings.Cut(encoded, "q")
			decoded, err = new(sixel.Decoder).Decode(strings.NewReader(payload))
		}
		if err != nil {
			t.Fatal(err)
		}
		if decoded.Bounds().Dx() > columns*8 || decoded.Bounds().Dy() > p.Rows*16 {
			t.Fatalf("protocol %d overflows cells: %v", protocol, decoded.Bounds())
		}
		if decoded.Bounds().Dy() == 0 {
			t.Fatal("clipped preview is empty")
		}
	}
	if columns, rows := preview.Size(40, SixelImages, 0, 0); columns != 0 || rows != 0 {
		t.Fatal("Sixel guessed cell size")
	}
	if DecodePreview(strings.NewReader("not an image")) != nil {
		t.Fatal("invalid image accepted")
	}
}

func TestImageTerminalCapabilityFallback(t *testing.T) {
	for _, tc := range []struct {
		env  map[string]string
		want ImageProtocol
	}{
		{map[string]string{"TERM": "xterm-kitty"}, KittyImages},
		{map[string]string{"TERM_PROGRAM": "ghostty"}, KittyImages},
		{map[string]string{"TERM": "foot"}, SixelImages},
		{map[string]string{"TERM_PROGRAM": "iTerm.app", "TERM_PROGRAM_VERSION": "3.6.1"}, KittyFileImages},
		{map[string]string{"TERM_PROGRAM": "iTerm.app", "TERM_PROGRAM_VERSION": "3.5.9"}, NoImages},
		{map[string]string{"KITTY_WINDOW_ID": "1", "TERM_PROGRAM": "iTerm.app", "TERM_PROGRAM_VERSION": "3.5.9"}, KittyImages},
		{map[string]string{"WEZTERM_VERSION": "1", "TERM_PROGRAM": "iTerm.app", "TERM_PROGRAM_VERSION": "3.6.1"}, KittyImages},
		{map[string]string{"WT_SESSION": "session"}, SixelImages},
		{map[string]string{"TERM": "xterm-256color"}, NoImages},
		{map[string]string{"TERM": "xterm-kitty", "TMUX": "socket"}, NoImages},
		{map[string]string{"TERM": "foot", "ZELLIJ": "0"}, NoImages},
	} {
		if got := DetectImages(func(key string) string { return tc.env[key] }); got != tc.want {
			t.Fatalf("%v: %d", tc.env, got)
		}
	}
}

func TestImagePreviewRejectsOversizedRaster(t *testing.T) {
	var input bytes.Buffer
	if err := png.Encode(&input, image.NewRGBA(image.Rect(0, 0, 1, 1))); err != nil {
		t.Fatal(err)
	}
	data := input.Bytes()
	binary.BigEndian.PutUint32(data[16:20], 8192)
	binary.BigEndian.PutUint32(data[20:24], 8192)
	binary.BigEndian.PutUint32(data[29:33], crc32.ChecksumIEEE(data[12:29]))
	if DecodePreview(bytes.NewReader(data)) != nil {
		t.Fatal("oversized raster decoded")
	}
}

func TestImagePreviewKittyFileLifetime(t *testing.T) {
	t.Chdir(t.TempDir())
	t.Setenv("TMPDIR", ".")
	preview := &ImagePreview{Pixels: image.NewRGBA(image.Rect(0, 0, 160, 80))}
	if err := preview.PrepareFile(); err != nil {
		t.Fatal(err)
	}
	path := preview.file
	defer preview.Close()
	if !filepath.IsAbs(path) {
		t.Fatal("local-file transport is relative to the terminal process")
	}
	encoded := (ImagePlacement{Image: preview, Columns: 20, Rows: 3, First: 1, TotalRows: 5}).Encode(KittyFileImages, 0, 0, 42)
	if !strings.Contains(encoded, "t=f") || !strings.Contains(encoded, "y=16") || !strings.Contains(encoded, "h=48") {
		t.Fatalf("invalid clipped file transport: %q", encoded)
	}
	if _, err := os.Stat(path); err != nil {
		t.Fatal(err)
	}
	preview.Close()
	if _, err := os.Stat(path); !os.IsNotExist(err) {
		t.Fatalf("transport file retained: %v", err)
	}
}

func TestImageThumbnailSizeAndHalfBlocks(t *testing.T) {
	square := &ImagePreview{Pixels: image.NewRGBA(image.Rect(0, 0, 160, 160))}
	for y := range 160 {
		for x := range 160 {
			c := color.RGBA{220, 40, 30, 255}
			if y >= 80 {
				c = color.RGBA{30, 80, 220, 255}
			}
			square.Pixels.Set(x, y, c)
		}
	}
	for _, tc := range []struct {
		name               string
		protocol           ImageProtocol
		cellW, cellH       int
		wantCols, wantRows int
	}{
		{"kitty", KittyImages, 0, 0, 6, 3},
		{"kitty-file", KittyFileImages, 0, 0, 6, 3},
		{"half-block fallback", NoImages, 0, 0, 6, 3},
		{"sixel", SixelImages, 8, 16, 6, 3},
		{"sixel unknown cells", SixelImages, 0, 0, 0, 0},
	} {
		cols, rows := square.ThumbnailSize(10, 3, tc.protocol, tc.cellW, tc.cellH)
		if cols != tc.wantCols || rows != tc.wantRows {
			t.Fatalf("%s: got %dx%d, want %dx%d", tc.name, cols, rows, tc.wantCols, tc.wantRows)
		}
	}

	lines := square.HalfBlocks(6, 2)
	if len(lines) != 2 {
		t.Fatalf("half-block rows = %d, want 2", len(lines))
	}
	for i, line := range lines {
		if got := strings.Count(line, "▀"); got != 6 {
			t.Fatalf("row %d cells = %d, want 6: %q", i, got, line)
		}
		if !strings.HasSuffix(line, Reset) {
			t.Fatalf("row %d missing reset: %q", i, line)
		}
	}
	if !strings.Contains(lines[0], "\x1b[38;2;220;40;30m") || !strings.Contains(lines[1], "\x1b[48;2;30;80;220m") {
		t.Fatalf("unexpected half-block colors: %q", lines)
	}
}

func TestImagePreviewHiDPIDecodeAndEncode(t *testing.T) {
	src := image.NewRGBA(image.Rect(0, 0, 1600, 900))
	for y := range 900 {
		for x := range 1600 {
			src.Set(x, y, color.RGBA{uint8(x % 256), uint8(y % 256), 180, 255})
		}
	}
	var input bytes.Buffer
	if err := png.Encode(&input, src); err != nil {
		t.Fatal(err)
	}
	preview := DecodePreview(&input)
	if preview == nil {
		t.Fatal("valid HiDPI PNG refused")
	}
	if got := preview.Pixels.Bounds().Size(); got != image.Pt(1600, 900) {
		t.Fatalf("decoded preview downscaled prematurely: got %v, want (1600,900)", got)
	}
	const cellW, cellH = 18, 36
	cols, rows := preview.Size(80, KittyImages, cellW, cellH)
	if cols < 40 || rows < 10 {
		t.Fatalf("expected larger transcript cell box, got %dx%d", cols, rows)
	}
	encoded := (ImagePlacement{Image: preview, Columns: cols, Rows: rows, TotalRows: rows}).Encode(KittyImages, cellW, cellH, 7)
	var data strings.Builder
	for _, chunk := range strings.Split(encoded, "\x1b_G")[1:] {
		_, payload, _ := strings.Cut(chunk, ";")
		payload, _, _ = strings.Cut(payload, "\x1b\\")
		data.WriteString(payload)
	}
	raw, err := base64.StdEncoding.DecodeString(data.String())
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := png.Decode(bytes.NewReader(raw))
	if err != nil {
		t.Fatal(err)
	}
	if decoded.Bounds().Dx() <= cols*8 || decoded.Bounds().Dy() <= rows*16 {
		t.Fatalf("encoded Kitty image still crushed to 8x16 cells: %v for %dx%d cells at %dx%d px/cell", decoded.Bounds(), cols, rows, cellW, cellH)
	}
	if decoded.Bounds().Dx() > cols*cellW || decoded.Bounds().Dy() > rows*cellH {
		t.Fatalf("encoded Kitty image overflows real cell box: %v > %dx%d", decoded.Bounds(), cols*cellW, rows*cellH)
	}
}

func TestImageCapabilityQueriesAndParsers(t *testing.T) {
	qKnown := ImageCapabilityQueries(func(k string) string {
		if k == "TERM_PROGRAM" {
			return "ghostty"
		}
		return ""
	})
	if qKnown != "\x1b[16t" {
		t.Fatalf("known terminal query = %q, want CSI 16t only", qKnown)
	}

	qUnknown := ImageCapabilityQueries(func(k string) string {
		if k == "TERM" {
			return "xterm-256color"
		}
		return ""
	})
	if !strings.Contains(qUnknown, "\x1b[16t") || !strings.Contains(qUnknown, "\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\") {
		t.Fatalf("unknown terminal query missing CSI 16t or Kitty probe: %q", qUnknown)
	}

	qTmux := ImageCapabilityQueries(func(k string) string {
		if k == "TMUX" {
			return "/tmp/tmux-1000/default,1,0"
		}
		return ""
	})
	if !strings.Contains(qTmux, "\x1bPtmux;\x1b\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\x1b\\\x1b\\") {
		t.Fatalf("tmux query missing DCS passthrough Kitty probe: %q", qTmux)
	}

	if qDumb := ImageCapabilityQueries(func(k string) string {
		if k == "TERM" {
			return "dumb"
		}
		return ""
	}); qDumb != "" {
		t.Fatalf("dumb terminal should not be queried: %q", qDumb)
	}

	if !ParseKittyProbeReply("\x1b_Gi=31;OK\x1b\\") {
		t.Fatal("positive Kitty probe reply rejected")
	}
	if ParseKittyProbeReply("\x1b_Gi=31;EINVAL\x1b\\") || ParseKittyProbeReply("\x1b]11;rgb:0/0/0\a") {
		t.Fatal("non-OK reply accepted as Kitty probe")
	}

	if w, h, ok := ParseCellSizeReply("\x1b[6;36;18t"); !ok || w != 18 || h != 36 {
		t.Fatalf("CSI 16t parse = (%d,%d,%v), want (18,36,true)", w, h, ok)
	}
	for _, bad := range []string{"\x1b[6;0;18t", "\x1b[6;36t", "\x1b[6;999;18t", "\x1b[4;36;18t"} {
		if _, _, ok := ParseCellSizeReply(bad); ok {
			t.Fatalf("invalid CSI 16t reply accepted: %q", bad)
		}
	}
}

func TestImageFrameTmuxPassthrough(t *testing.T) {
	preview := &ImagePreview{Pixels: image.NewRGBA(image.Rect(0, 0, 64, 64))}
	frame := ImageFrame{
		Protocol:        KittyImages,
		CellWidth:       16,
		CellHeight:      32,
		TmuxPassthrough: true,
		Placements:      []ImagePlacement{{Image: preview, X: 2, Y: 3, Columns: 4, Rows: 2, TotalRows: 2}},
	}
	painted := frame.Paint()
	if !strings.HasPrefix(painted, "\x1b7\x1b[4;3H\x1bPtmux;\x1b\x1b_G") || !strings.HasSuffix(painted, "\x1b\x1b\\\x1b\\\x1b8") {
		t.Fatalf("unexpected tmux passthrough paint framing: %q", painted)
	}
	cleared := frame.Clear()
	if !strings.Contains(cleared, "\x1bPtmux;\x1b\x1b_G") {
		t.Fatalf("expected tmux passthrough delete sequence in Clear(): %q", cleared)
	}
}

func TestUISnapshotImagePreviewHalfBlocks(t *testing.T) {
	img := image.NewRGBA(image.Rect(0, 0, 128, 64))
	for y := range 64 {
		for x := range 128 {
			r := uint8(x * 2)
			g := uint8(y * 4)
			b := uint8(255 - x*2)
			if x >= 40 && x < 88 && y >= 18 && y < 46 {
				r, g, b = 245, 248, 252
			}
			img.Set(x, y, color.RGBA{r, g, b, 255})
		}
	}
	preview := &ImagePreview{Pixels: img}
	cols, rows := preview.ThumbnailSize(24, 6, NoImages, 0, 0)
	lines := preview.HalfBlocks(cols, rows)
	uisnapshot.AssertTerminal(t, "testdata/snapshots/image_preview_halfblocks.txt", lines, cols)
}
