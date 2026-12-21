package launch

import (
	"bytes"
	"crypto/sha256"
	"encoding/base64"
	"encoding/json"
	"fmt"
	"image"
	"image/png"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
	"golang.org/x/image/draw"
)

type terminalImagePlacementExport struct {
	X           int    `json:"x"`
	Y           int    `json:"y"`
	Columns     int    `json:"columns"`
	Rows        int    `json:"rows"`
	PixelWidth  int    `json:"pixelWidth"`
	PixelHeight int    `json:"pixelHeight"`
	CellWidth   int    `json:"cellWidth"`
	CellHeight  int    `json:"cellHeight"`
	Alt         string `json:"alt"`
	DataURL     string `json:"dataUrl"`
}

type terminalImageStoryFrame struct {
	ID       string                         `json:"id"`
	Title    string                         `json:"title"`
	Subtitle string                         `json:"subtitle"`
	Columns  int                            `json:"columns"`
	Rows     []string                       `json:"rows"`
	Images   []terminalImagePlacementExport `json:"images"`
}

// extractKittyPNG decodes the first Kitty graphics PNG transmission emitted by
// terminalui.ImageFrame.Paint() so the Storybook story renders the exact bytes
// produced by the real TUI encoder.
func extractKittyPNG(painted string) ([]byte, int, int, error) {
	var b64 strings.Builder
	rest := painted
	for {
		start := strings.Index(rest, "\x1b_G")
		if start < 0 {
			break
		}
		rest = rest[start+3:]
		end := strings.Index(rest, "\x1b\\")
		if end < 0 {
			return nil, 0, 0, fmt.Errorf("unterminated Kitty APC sequence")
		}
		body := rest[:end]
		rest = rest[end+2:]
		header, payload, ok := strings.Cut(body, ";")
		if !ok {
			continue
		}
		if strings.Contains(header, "a=d") {
			continue
		}
		b64.WriteString(payload)
		if !strings.Contains(header, "m=1") {
			break
		}
	}
	if b64.Len() == 0 {
		return nil, 0, 0, fmt.Errorf("no Kitty PNG payload found in painted output")
	}
	raw, err := base64.StdEncoding.DecodeString(b64.String())
	if err != nil {
		return nil, 0, 0, fmt.Errorf("decode Kitty base64 PNG: %w", err)
	}
	cfg, err := png.DecodeConfig(bytes.NewReader(raw))
	if err != nil {
		return nil, 0, 0, fmt.Errorf("decode Kitty PNG config: %w", err)
	}
	return raw, cfg.Width, cfg.Height, nil
}

// encodeLegacyPreview reproduces the pre-fix pipeline (384x160 decode ceiling,
// 8x16 cell assumption, ApproxBiLinear resampling) for side-by-side comparison.
func encodeLegacyPreview(src image.Image, cols, rows int) ([]byte, int, int, error) {
	b := src.Bounds()
	sw, sh := b.Dx(), b.Dy()
	capW, capH := sw, sh
	if capW > 384 || capH > 160 {
		if capW*160 >= capH*384 {
			capH = max(1, capH*384/capW)
			capW = 384
		} else {
			capW = max(1, capW*160/capH)
			capH = 160
		}
	}
	decoded := image.NewRGBA(image.Rect(0, 0, capW, capH))
	draw.ApproxBiLinear.Scale(decoded, decoded.Bounds(), src, b, draw.Over, nil)

	maxW, maxH := cols*8, rows*16
	outW, outH := capW, capH
	if outW > maxW || outH > maxH {
		if outW*maxH >= outH*maxW {
			outH = max(1, outH*maxW/outW)
			outW = maxW
		} else {
			outW = max(1, outW*maxH/outH)
			outH = maxH
		}
	}
	dst := image.NewRGBA(image.Rect(0, 0, outW, outH))
	draw.ApproxBiLinear.Scale(dst, dst.Bounds(), decoded, decoded.Bounds(), draw.Over, nil)

	var buf bytes.Buffer
	if err := png.Encode(&buf, dst); err != nil {
		return nil, 0, 0, err
	}
	return buf.Bytes(), outW, outH, nil
}

func padRow(text string, width int) string {
	runes := []rune(text)
	if len(runes) >= width {
		return string(runes[:width])
	}
	return text + strings.Repeat(" ", width-len(runes))
}

func buildTranscriptImageRows(width, imgCols, imgRows int, header, badge, caption string) []string {
	rows := make([]string, 0, imgRows+6)
	rows = append(rows,
		"\x1b[1;38;2;226;232;240m"+padRow(header, width-len(badge))+"\x1b[0m\x1b[38;2;125;211;252m"+badge+"\x1b[0m",
		"\x1b[38;2;71;85;105m"+strings.Repeat("─", width)+"\x1b[0m",
		"\x1b[38;2;52;211;153m●\x1b[0m \x1b[1;38;2;248;250;252mimage_preview_sample.png\x1b[0m \x1b[38;2;148;163;184m(1280×720 PNG)\x1b[0m",
	)
	topBorder := "  \x1b[38;2;51;65;85m┌" + strings.Repeat("─", imgCols) + "┐\x1b[0m"
	rows = append(rows, topBorder)
	for range imgRows {
		rows = append(rows, "  \x1b[38;2;51;65;85m│\x1b[0m"+strings.Repeat(" ", imgCols)+"\x1b[38;2;51;65;85m│\x1b[0m")
	}
	botBorder := "  \x1b[38;2;51;65;85m└" + strings.Repeat("─", imgCols) + "┘\x1b[0m"
	rows = append(rows, botBorder)
	rows = append(rows, "  \x1b[38;2;148;163;184m"+caption+"\x1b[0m")
	return rows
}

func buildComposerImageRows(width, cardW, thumbRows int) []string {
	inner := cardW - 2
	label1 := padRow(" #1 image_preview_sample.png", inner)
	label2 := padRow(" #2 pipeline-chart.png", inner)
	top := "  \x1b[38;2;71;85;105m╭" + strings.Repeat("─", inner) + "╮  ╭" + strings.Repeat("─", inner) + "╮\x1b[0m"
	hdr := "  \x1b[38;2;71;85;105m│\x1b[0m\x1b[38;2;148;163;184m" + label1 + "\x1b[0m\x1b[38;2;71;85;105m│  │\x1b[0m\x1b[38;2;148;163;184m" + label2 + "\x1b[0m\x1b[38;2;71;85;105m│\x1b[0m"
	rows := []string{
		"\x1b[38;2;148;163;184m  Attached images (2) · native Kitty thumbnails\x1b[0m",
		top,
		hdr,
	}
	for range thumbRows {
		rows = append(rows, "  \x1b[38;2;71;85;105m│\x1b[0m"+strings.Repeat(" ", inner)+"\x1b[38;2;71;85;105m│  │\x1b[0m"+strings.Repeat(" ", inner)+"\x1b[38;2;71;85;105m│\x1b[0m")
	}
	bot := "  \x1b[38;2;71;85;105m╰" + strings.Repeat("─", inner) + "╯  ╰" + strings.Repeat("─", inner) + "╯\x1b[0m"
	rows = append(rows,
		bot,
		"\x1b[38;2;71;85;105m"+strings.Repeat("─", width)+"\x1b[0m",
		"  \x1b[1;38;2;56;189;248m❯\x1b[0m \x1b[38;2;241;245;249mCompare the legacy vs HiDPI Kitty pipeline and verify tmux passthrough\x1b[0m\x1b[7m \x1b[0m",
	)
	return rows
}

func TestUISnapshotNativeImagePreview(t *testing.T) {
	samplePath := filepath.Join("testdata", "image_preview_sample.png")
	rawSample, err := os.ReadFile(samplePath)
	if err != nil {
		t.Fatalf("read sample PNG: %v", err)
	}
	preview := terminalui.DecodePreview(bytes.NewReader(rawSample))
	if preview == nil {
		t.Fatalf("DecodePreview returned nil for %s", samplePath)
	}
	defer preview.Close()

	const (
		frameWidth = 88
		cellW      = 18
		cellH      = 36
	)

	imgCols, imgRows := preview.Size(frameWidth-6, terminalui.KittyImages, cellW, cellH)
	hiPlacement := terminalui.ImagePlacement{
		Image:     preview,
		X:         3,
		Y:         4,
		Columns:   imgCols,
		Rows:      imgRows,
		TotalRows: imgRows,
	}
	hiFrame := terminalui.ImageFrame{
		Protocol:   terminalui.KittyImages,
		CellWidth:  cellW,
		CellHeight: cellH,
		Placements: []terminalui.ImagePlacement{hiPlacement},
	}
	hiPainted := hiFrame.Paint()
	hiPNG, hiW, hiH, err := extractKittyPNG(hiPainted)
	if err != nil {
		t.Fatalf("extract HiDPI Kitty PNG: %v", err)
	}
	if hiW < 900 || hiH < 500 {
		t.Fatalf("expected HiDPI transmitted PNG >= 900x500, got %dx%d", hiW, hiH)
	}

	hiRows := buildTranscriptImageRows(
		frameWidth,
		imgCols,
		imgRows,
		" mekugi-tui · HiDPI inline image preview",
		"Kitty · CSI 16t ",
		fmt.Sprintf("Kitty graphics · %d×%d cells · %d×%d px/cell · %d×%d px · CatmullRom", imgCols, imgRows, cellW, cellH, hiW, hiH),
	)

	snapshotPath := filepath.Join("testdata", "snapshots", "native-image-preview.txt")
	uisnapshot.AssertTerminal(t, snapshotPath, hiRows, frameWidth)

	storyDir := os.Getenv("MEKUGI_TERMINAL_STORY_DIR")
	if storyDir == "" {
		return
	}

	srcImg, _, err := image.Decode(bytes.NewReader(rawSample))
	if err != nil {
		t.Fatalf("decode sample PNG for legacy comparison: %v", err)
	}
	legacyPNG, legW, legH, err := encodeLegacyPreview(srcImg, imgCols, imgRows)
	if err != nil {
		t.Fatalf("encode legacy PNG: %v", err)
	}
	legacyRows := buildTranscriptImageRows(
		frameWidth,
		imgCols,
		imgRows,
		" mekugi-tui · Legacy inline image preview",
		"384×160 cap ",
		fmt.Sprintf("Legacy pipeline · %d×%d cells · 8×16 px/cell · %d×%d px · ApproxBiLinear", imgCols, imgRows, legW, legH),
	)

	const (
		cardW       = 30
		thumbMaxCol = cardW - 4
		thumbMaxRow = 5
	)
	tCols, tRows := preview.ThumbnailSize(thumbMaxCol, thumbMaxRow, terminalui.KittyImages, cellW, cellH)
	thumb1 := terminalui.ImagePlacement{
		Image:     preview,
		X:         4,
		Y:         3,
		Columns:   tCols,
		Rows:      tRows,
		TotalRows: tRows,
	}
	thumb1Painted := (terminalui.ImageFrame{
		Protocol:   terminalui.KittyImages,
		CellWidth:  cellW,
		CellHeight: cellH,
		Placements: []terminalui.ImagePlacement{thumb1},
	}).Paint()
	thumbPNG, thumbW, thumbH, err := extractKittyPNG(thumb1Painted)
	if err != nil {
		t.Fatalf("extract composer thumbnail Kitty PNG: %v", err)
	}
	thumbDataURL := "data:image/png;base64," + base64.StdEncoding.EncodeToString(thumbPNG)
	composerRows := buildComposerImageRows(frameWidth, cardW, tRows)

	baseline, err := os.ReadFile(snapshotPath)
	if err != nil {
		t.Fatalf("read snapshot baseline: %v", err)
	}

	payload := struct {
		Snapshot     string                    `json:"snapshot"`
		SnapshotHash string                    `json:"snapshotHash"`
		Frames       []terminalImageStoryFrame `json:"frames"`
	}{
		Snapshot:     filepath.Base(snapshotPath),
		SnapshotHash: fmt.Sprintf("%x", sha256.Sum256(baseline)),
		Frames: []terminalImageStoryFrame{
			{
				ID:       "native-hidpi",
				Title:    "Native HiDPI Kitty Preview",
				Subtitle: fmt.Sprintf("1280×720 source → %d×%d Kitty PNG · %d×%d cells @ %d×%d px/cell · CatmullRom", hiW, hiH, imgCols, imgRows, cellW, cellH),
				Columns:  frameWidth,
				Rows:     hiRows,
				Images: []terminalImagePlacementExport{{
					X:           hiPlacement.X,
					Y:           hiPlacement.Y,
					Columns:     hiPlacement.Columns,
					Rows:        hiPlacement.Rows,
					PixelWidth:  hiW,
					PixelHeight: hiH,
					CellWidth:   cellW,
					CellHeight:  cellH,
					Alt:         "HiDPI Kitty inline image preview",
					DataURL:     "data:image/png;base64," + base64.StdEncoding.EncodeToString(hiPNG),
				}},
			},
			{
				ID:       "legacy-384x160",
				Title:    "Before: Legacy 384×160 Cap",
				Subtitle: fmt.Sprintf("1280×720 source → %d×%d PNG · %d×%d cells @ 8×16 px/cell · ApproxBiLinear", legW, legH, imgCols, imgRows),
				Columns:  frameWidth,
				Rows:     legacyRows,
				Images: []terminalImagePlacementExport{{
					X:           hiPlacement.X,
					Y:           hiPlacement.Y,
					Columns:     hiPlacement.Columns,
					Rows:        hiPlacement.Rows,
					PixelWidth:  legW,
					PixelHeight: legH,
					CellWidth:   8,
					CellHeight:  16,
					Alt:         "Legacy blurry inline image preview",
					DataURL:     "data:image/png;base64," + base64.StdEncoding.EncodeToString(legacyPNG),
				}},
			},
			{
				ID:       "composer-native",
				Title:    "Composer Native Kitty Thumbnails",
				Subtitle: fmt.Sprintf("2 attached thumbnails · %d×%d px each · %d×%d cells @ %d×%d px/cell", thumbW, thumbH, tCols, tRows, cellW, cellH),
				Columns:  frameWidth,
				Rows:     composerRows,
				Images: []terminalImagePlacementExport{
					{
						X:           4,
						Y:           3,
						Columns:     tCols,
						Rows:        tRows,
						PixelWidth:  thumbW,
						PixelHeight: thumbH,
						CellWidth:   cellW,
						CellHeight:  cellH,
						Alt:         "Composer thumbnail #1",
						DataURL:     thumbDataURL,
					},
					{
						X:           4 + cardW + 2,
						Y:           3,
						Columns:     tCols,
						Rows:        tRows,
						PixelWidth:  thumbW,
						PixelHeight: thumbH,
						CellWidth:   cellW,
						CellHeight:  cellH,
						Alt:         "Composer thumbnail #2",
						DataURL:     thumbDataURL,
					},
				},
			},
		},
	}

	data, err := json.MarshalIndent(payload, "", "  ")
	if err != nil {
		t.Fatalf("marshal image-preview.json: %v", err)
	}
	if err := os.WriteFile(filepath.Join(storyDir, "image-preview.json"), append(data, 10), 0o644); err != nil {
		t.Fatalf("write image-preview.json: %v", err)
	}
}
