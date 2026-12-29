package sessionpresentation

import (
	"context"
	"strings"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/contracts/observation"
)

type stubFeatureReader struct {
	values map[string]observation.FeatureUse
	err    error
}

func (s stubFeatureReader) ReadFeatureUse(_ context.Context, _ []string) (map[string]observation.FeatureUse, error) {
	return s.values, s.err
}

func TestReadNativeFeatureUseAggregatesVisualizationAndFixes(t *testing.T) {
	reader := stubFeatureReader{
		values: map[string]observation.FeatureUse{
			"root": {
				ReloadSourceFailures:               1,
				Followups:                          2,
				SpawnSources:                       3,
				FollowupSources:                    1,
				AssignmentSources:                  4,
				FigureHelpCalls:                    2,
				FigureHelpIndex:                    1,
				FigureHelpByType:                   1,
				FigureCalls:                        3,
				FigureValid:                        2,
				FigureRejected:                     1,
				FigureRetained:                     2,
				FigureReports:                      1,
				AsyncQuestionRequests:              1,
				AsyncQuestions:                     2,
				AsyncPreviewTextOptions:            1,
				AsyncPreviewFigureRequests:         1,
				AsyncPreviewFigureOptions:          2,
				AsyncPreviewFigureRejectedRequests: 1,
			},
			"child": {
				ReloadSourceFailures:       2,
				Followups:                  1,
				SpawnSources:               1,
				FollowupSources:            2,
				AssignmentSources:          3,
				FigureHelpCalls:            1,
				FigureHelpUnknown:          1,
				FigureCalls:                2,
				FigureValid:                2,
				FigureRetained:             1,
				FigureOmitted:              1,
				FigureReceiptsOmitted:      1,
				AsyncQuestionRequests:      1,
				AsyncQuestions:             1,
				AsyncPreviewFigureRequests: 1,
				AsyncPreviewFigureOptions:  1,
			},
		},
	}

	snap := ReadNativeFeatureUse(context.Background(), "root", []string{"child"}, reader)
	if snap.Err != nil {
		t.Fatalf("unexpected error: %v", snap.Err)
	}
	if snap.Self.FigureHelpCalls != 2 || snap.Descendants.FigureHelpUnknown != 1 {
		t.Fatalf("unexpected figure help counts: self=%+v desc=%+v", snap.Self, snap.Descendants)
	}
	if snap.Descendants.FigureOmitted != 1 || snap.Descendants.FigureReceiptsOmitted != 1 {
		t.Fatalf("unexpected figure omission counts: %+v", snap.Descendants)
	}
	if snap.Self.AsyncPreviewFigureOptions != 2 || snap.Descendants.AsyncPreviewFigureOptions != 1 {
		t.Fatalf("unexpected async preview counts: self=%+v desc=%+v", snap.Self, snap.Descendants)
	}
	if snap.Self.ReloadSourceFailures != 1 || snap.Descendants.ReloadSourceFailures != 2 {
		t.Fatalf("unexpected reload failure counts: self=%+v desc=%+v", snap.Self, snap.Descendants)
	}

	fields := FeatureFields("root", snap)
	seenGroups := map[string]bool{}
	for _, field := range fields {
		seenGroups[field.Group] = true
	}
	for _, expected := range []string{"Figures", "Async questions"} {
		if !seenGroups[expected] {
			t.Fatalf("expected group %q in FeatureFields, got %v", expected, seenGroups)
		}
	}
}

func TestReadNativeFeatureUseFailsOnIncompleteSnapshot(t *testing.T) {
	reader := stubFeatureReader{
		values: map[string]observation.FeatureUse{
			"root": {},
		},
	}
	snap := ReadNativeFeatureUse(context.Background(), "root", []string{"missing-child"}, reader)
	if snap.Err == nil {
		t.Fatalf("expected error on incomplete snapshot, got nil")
	}
}

func TestInvocationRowsIncludeDescendantOnlyFeatures(t *testing.T) {
	reader := stubFeatureReader{values: map[string]observation.FeatureUse{
		"root": {Invocations: map[string]uint64{"helper.mcat": 3}},
		"a":    {Invocations: map[string]uint64{"ui.Badge": 2}},
		"b":    {Invocations: map[string]uint64{"ui.Badge": 1, "tool.cd": 1}},
	}}
	snap := ReadNativeFeatureUse(t.Context(), "root", []string{"a", "b"}, reader)
	want := map[string]string{"Shell helpers/mcat": "3:0", "UI primitives/Badge": "0:3", "Tools/cd": "0:1"}
	for _, field := range FeatureFields("root", snap) {
		key := field.Group + "/" + field.Label
		if values, ok := want[key]; ok && strings.Join(field.Values, ":") == values {
			delete(want, key)
		}
	}
	if len(want) > 0 {
		t.Fatalf("missing rows: %v", want)
	}
}
