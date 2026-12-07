package launch

import (
	"encoding/json/jsontext"
	"testing"
)

func TestIsDirectOmittedCommand(t *testing.T) {
	t.Parallel()
	for _, tc := range []struct {
		name   string
		fields map[string]jsontext.Value
		want   bool
	}{
		{
			name: "omitFromTranscript true",
			fields: map[string]jsontext.Value{
				"display": jsontext.Value(`{"script":"true","omitFromTranscript":true}`),
			},
			want: true,
		},
		{
			name: "omitFromTranscript absent stays visible",
			fields: map[string]jsontext.Value{
				"display": jsontext.Value(`{"script":"true"}`),
			},
			want: false,
		},
		{
			name: "missing display stays visible",
			fields: map[string]jsontext.Value{
				"command": jsontext.Value(`"true"`),
			},
			want: false,
		},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if got := isDirectOmittedCommand(tc.fields); got != tc.want {
				t.Fatalf("isDirectOmittedCommand() = %v, want %v", got, tc.want)
			}
		})
	}
}
