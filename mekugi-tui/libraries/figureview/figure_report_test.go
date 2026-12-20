package figureview

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/charmbracelet/x/ansi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotFigureReports(t *testing.T) {
	for _, tc := range []struct {
		name  string
		width int
		raw   string
	}{
		{"architecture", 40, `{"blocks":[{"edges":[{"from":"a","to":"b"},{"from":"b","to":"c"}],"nodes":[{"id":"a","label":"Recorder"},{"id":"b","label":"Decoder"},{"id":"c","label":"Archive"}],"title":"Audio pipeline","type":"diagram"},{"items":[{"text":"Record ten seconds of speech.","title":"Capture a sample"},{"code":"time decode sample.wav","title":"Measure decoding"}],"title":"Reproduce the delay","type":"steps"}],"title":"Tracing the upload","type":"report","version":2}`},
		{"benchmark", 56, `{"blocks":[{"aggregate":"passed","counts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"items":[{"label":"Linux build","state":"passed"}],"layout":"inline","title":"Verification","type":"status"},{"items":[{"better":"lower","delta":true,"interpretation":"favorable","label":"Latency","unit":"%","value":-24},{"better":"lower","delta":true,"interpretation":"favorable","label":"Memory","unit":"%","value":-7},{"better":"higher","delta":true,"interpretation":"favorable","label":"Throughput","unit":"%","value":18}],"layout":"strip","title":"Change from baseline","type":"metrics"},{"items":[{"interpretation":"neutral","label":"Before","value":100},{"interpretation":"neutral","label":"After","value":76}],"title":"Time per clip","type":"bar","unit":"ms"},{"labels":["A","B","C"],"series":[{"name":"ms","values":[78,76,75]}],"title":"Warm runs","type":"trend"}],"title":"Decoder benchmark","type":"report","version":2}`},
		{"comparison", 76, `{"blocks":[{"text":"Studio handles overlapping voices better. Pocket needs less disk space.","type":"text"},{"type":"bar","title":"Word error rate","unit":"%","items":[{"label":"Studio","value":5.8,"interpretation":"neutral"},{"label":"Pocket","value":9.4,"interpretation":"neutral"}]},{"criteria":["Speech","Overlap"],"items":[{"label":"Pocket","scores":[4,2]},{"label":"Studio","scores":[5,4]}],"max":5,"title":"Listening tests","type":"ratings"},{"columns":["Model","Size"],"rows":[["Pocket","1 GB"],["Studio","3 GB"]],"title":"Storage","type":"table"}],"title":"Transcription models","type":"report","version":2}`},
		{"malformed", 56, `{"blocks":[{"text":"First sample retained.","type":"text"},{"title":"Nested","type":"report"},{"columns":["Model","Size"],"rows":[["Pocket","1 GB"],["Studio","3 GB"]],"title":"Storage","type":"table"}],"title":"Recovered results","type":"report","version":2}`},
		{"pr", 40, `{"blocks":[{"text":"The patch passed validation. Merge after the release freeze.","type":"text"},{"checkCounts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"checks":[{"label":"Linux build","state":"passed"}],"number":42,"observedAt":1797678000,"repo":"studio/audio","review":"approved","state":"open","title":"Cache parsed headers","type":"pr","url":"https://github.com/studio/audio/pull/42"},{"aggregate":"passed","counts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"items":[{"label":"Linux build","state":"passed"}],"layout":"inline","title":"Verification","type":"status"}],"title":"Release review","type":"report","version":2}`},
		{"recommendations", 76, `{"blocks":[{"text":"For field work","type":"heading"},{"text":"Choose Field Notes for offline recording. Use Mixer for a second microphone.","type":"text"},{"items":[{"description":"Mark moments and export individual clips.","headline":"Free","links":[{"label":"Manual","url":"https://example.org/manual"}],"metadata":["Linux","macOS"],"title":"Field Notes"},{"description":"Keep both speakers on separate tracks.","headline":"$12","title":"Mixer"},{"title":"Clip Log","headline":"Free","description":"Search transcripts by speaker."},{"title":"Sound Desk","headline":"$18","description":"Remove background noise before export."}],"layout":"list","title":"Recording apps","type":"cards"}],"title":"Recording interviews","type":"report","version":2}`},
		{"replay", 24, `{"blocks":[{"text":"At approval","type":"heading"},{"aggregate":"passed","counts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"items":[{"label":"Linux build","state":"passed"}],"layout":"inline","title":"Verification","type":"status"},{"items":[{"better":"lower","delta":true,"interpretation":"favorable","label":"Latency","unit":"%","value":-24},{"better":"lower","delta":true,"interpretation":"favorable","label":"Memory","unit":"%","value":-7},{"better":"higher","delta":true,"interpretation":"favorable","label":"Throughput","unit":"%","value":18}],"layout":"strip","title":"Change from baseline","type":"metrics"},{"checkCounts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"checks":[{"label":"Linux build","state":"passed"}],"number":42,"observedAt":1797678000,"repo":"studio/audio","review":"approved","state":"open","title":"Cache parsed headers","type":"pr","url":"https://github.com/studio/audio/pull/42"}],"title":"Saved release check","type":"report","version":2}`},
		{"timeline", 24, `{"blocks":[{"axis":{"kind":"number","label":"Elapsed","max":10,"min":0,"unit":"min"},"lanes":[{"label":"Build","spans":[{"end":6,"start":0,"state":"passed"}]},{"label":"Review","spans":[{"end":6,"start":2,"state":"blocked"},{"end":9,"start":6,"state":"passed"}]}],"markers":[{"at":9,"label":"Approved"}],"title":"Build and review","type":"timeline"},{"text":"Review waited four minutes for the build.","type":"text"}],"title":"Release decision","type":"report","version":2}`},
		{"ratings", 56, `{"version":2,"type":"report","title":"Editor comparison","blocks":[{"type":"ratings","title":"Editor ratings","criteria":["Speed","Ease of use","Extensions","Privacy","Value"],"max":5,"items":[{"label":"Studio","scores":[5,3,5,4,2]},{"label":"Draft","scores":[4,4,4,4,3]},{"label":"Writer","scores":[3,3,3,4,4]},{"label":"Canvas","scores":[5,4,2,4,5]},{"label":"Notebook","scores":[4,3,5,4,2]},{"label":"Desk","scores":[3,4,4,4,3]}]}]}`},
		{"prhistory", 56, `{"version":2,"type":"report","title":"Review queue","blocks":[{"checkCounts":{"blocked":0,"cancelled":0,"failed":0,"passed":1,"pending":0,"running":0,"skipped":0,"total":1,"unknown":0},"checks":[{"label":"Linux build","state":"passed"}],"number":42,"observedAt":1797678000,"repo":"studio/audio","review":"changes_requested","state":"closed","title":"Replace the decoder","type":"pr","url":"https://github.com/studio/audio/pull/42"},{"checkCounts":{"blocked":0,"cancelled":0,"failed":0,"passed":0,"pending":0,"running":1,"skipped":0,"total":1,"unknown":0},"checks":[{"label":"Windows","state":"running"}],"number":45,"observedAt":1797678000,"repo":"studio/audio","review":"pending","state":"open","title":"Update the audio codec","type":"pr","url":"https://github.com/studio/audio/pull/45"}]}`},
	} {
		t.Run(tc.name, func(t *testing.T) {
			p := painter{Painter: &terminalui.Painter{}}
			figure := Parse(tc.raw)
			for _, width := range []int{76, 56, 40, 24} {
				rows := p.figureRows(figure, width)
				for _, line := range rows {
					if ansi.StringWidth(line) > width {
						t.Fatalf("exceeds %d: %q", width, line)
					}
				}
				rendered := strings.Join(rows, "\n")
				if strings.Contains(rendered, "unsupported") || strings.Contains(rendered, "Invalid") || strings.Contains(rendered, "unavailable") != (tc.name == "malformed") {
					t.Fatal(rendered)
				}
				if width == tc.width {
					uisnapshot.Assert(t, "testdata/snapshots/native-figure-report-"+tc.name+".txt", rendered+"\n")
				}
			}
		})
	}
}
