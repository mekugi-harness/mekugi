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

func TestDirectSearchOutputReliable(t *testing.T) {
	t.Parallel()
	if directSearchOutputReliable(true, `echo "=== SEARCH ==="; rg -n needle src/`, "rg -n needle src/", false) {
		t.Fatalf("search preceded by stripped echo must not count combined output lines as matches")
	}
	if !directSearchOutputReliable(true, "cd sub && rg -n needle src/", "rg -n needle src/", true) {
		t.Fatalf("search preceded only by cd should still count matches")
	}
	if directSearchOutputReliable(true, `cd sub && echo "=== SEARCH ==="; rg -n needle src/`, "rg -n needle src/", true) {
		t.Fatalf("search preceded by cd and stripped echo must not count combined output lines as matches")
	}
}
