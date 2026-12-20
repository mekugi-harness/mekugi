package figureview

import (
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/terminalui"

	"github.com/mekugi-harness/mekugi/mekugi-tui/testsupport/uisnapshot"
)

func TestUISnapshotFigureCards(t *testing.T) {
	for _, tc := range []struct {
		name, heading, body string
		width               int
	}{
		{"release-support", "Desktop release", `"layout":"list","items":[{"title":"Field Recorder 2.1","badge":"Supported","metadata":["macOS","Linux"],"facts":[{"label":"Released","value":"12 November 2026"}],"links":[{"label":"Release notes","url":"https://example.org/releases"}]}]`, 56},
		{"recommendations", "Recording apps", `"layout":"list","items":[{"title":"Field Recorder","description":"Mark moments and export clips."},{"title":"Tape Deck","description":"Record two microphones on separate tracks."}]`, 40},
		{"model-comparison", "Transcription models", `"layout":"compare","items":[{"title":"Pocket","headline":"1 GB","facts":[{"label":"Best for","value":"Notes"}]},{"title":"Studio","headline":"3 GB","facts":[{"label":"Best for","value":"Interviews"}]},{"title":"Archive","headline":"6 GB","facts":[{"label":"Best for","value":"Long sessions"}]}]`, 76},
		{"profile", "Interview tools", `"layout":"profile","items":[{"title":"Field Recorder","headline":"8 hours","metadata":["Battery life","Offline"],"description":"Export each clip separately."}]`, 40},
		{"image-alt", "錄音工具", `"items":[{"title":"隨身錄音機","thumbnail":{"alt":"錄音時間軸與波形預覽","data":"data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAPAAAAC0CAIAAAAl/ja/AAAEoUlEQVR4nO3bwY3kRBiG4V60CSw5kMImsCeOIHEjCQ5EwYEkuK0ER4IhB2LgMFIzcvd42u0q11+fn+ew0mhmWmXX6+oau/fDp89fLpDim9EDgJYETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEEzV4//fjD6CH8T9Ds8lJznaYFTRRBE0XQRKke9C9//zZ6CMykdNAvNU/X9HQDTlI66BlNehHGGBC0yaafo4O2gNGVLUd361eva7stQfe1/o7k/ao5QXOo3g/JywV98uUq+/AP+ODHEUE/Pkknfwuuc/h1Pmy0Vfeg60wSD9q5jo69GMptOZja8E+TCpoogiaKoIkiaKIImiiCZqTm90Oigu53t9t99B563OPLCbrfE5zbVz5b3xM9OMwJ+jBne/Y5/FnJJnMHfZ6qeFCboIeEdbaVkkc0CFpYhylykitvP+becpxKkYWj+Jb6yaCHn1YuZuGeZ4Juu1Rseh1TeNV2FvqtuHte+YnfHbzl2DQrRd5zb81+TfbbRex55ed+t0vQBeesn67X5KnOZBPtg66zju4ZQ53xd9pU1Pyrbn1Uj4z5zaAX57HCBG/y7vPqlS/rXJObLAb8evoXb98171Ssj+r2u3d/8n7QixmddIJfWz+ivAOsmWxDbx2g+9BEETRRBE0UQRNF0EQRNFEETRRBE+V+0L9//+v139svZ7R+RHkH+PXPv67/RnrrAN9coRezO91k3za6fkS3PznpIV+9nuzF9NfMfX1Ut9+9+5Pttxx1atgzhjrjbzWSxfRXq/nF+qgeGXOXPXSFGg6zKbutjZ7qTDYx+I/CrjUcZtOQCo6/3w5kzys/97vPBN02rNlrGKXrhqShPa/8xO8+uUILqwKzcMt96GkU2XHVvENy1SDoIif6DIqc5LI1X1qt0ENOtAuJW3NvOdTMwtxBD3G2d4bim+aFnKD7dfbuU/R4s9R8SQr60rOzsxV8jB5rf1TQTKf52i9oogiaKIImiqCJImiiCJqWhj+F6R702Z6rBdgZ5dinMEes0Fv/x9Fp669z+BM9Glwot+WoMJ0DZR/+ARuSckGTrffaL+i+1ncRdfYYMQTd3Xqvam7r6KCtSXQ1YIVWM/3YcjTmLWis0kFPGsd0A05SOuiLONioetCwiaCJImiiCJpdhn9edOHDp89fRo8BmrFCE0XQRBE0UQRNFEETRdBEETRRBE0UQRNF0EQRNFEETRRBE0XQRPk4egD5/v35u9dffvvHP6NGcgY+D93RIuXXZN2JLUcvKzW/+12eJuguHulV0z0ImiiCbu/xpdci3ZygiSJoogiaKIImiqDbe/yhiccrzQmaKILu4pGl1/Lcg6B7We9VzZ34cFJ3Pm13JEETxZaDKIImiqCJImiiCJoogiaKoIkiaKIImiiCJoqgiSJoogiaKIImiqCJImiiCJoogibKfywkux+8x4ZcAAAAAElFTkSuQmCC"}}]`, 24},
	} {
		t.Run(tc.name, func(t *testing.T) {
			f := &Figure{Heading: tc.heading, Kind: "cards", Frozen: `{"version":2,"type":"cards","title":"` + tc.heading + `",` + tc.body + "}"}
			p := painter{Painter: &terminalui.Painter{}}
			uisnapshot.Assert(t, "testdata/snapshots/native-figure-cards-"+tc.name+".txt", strings.Join(p.figureRows(f, tc.width), "\n")+"\n")
		})
	}
}
