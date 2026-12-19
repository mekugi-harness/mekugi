package launch

import (
	"slices"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
)

func slashNames(choices []completion.Choice) []string {
	names := make([]string, 0, len(choices))
	for _, choice := range choices {
		names = append(names, choice.Name)
	}
	return names
}

func TestSlashCompletionOmitsThreadCommandsWithoutMain(t *testing.T) {
	want := []string{"/skills", "/session", "/status", "/resume", "/quit"}
	slashCommandsFor := func(mainThread string) []completion.Choice {
		return slashCommandsForState(mainThread, "", nil, false)
	}
	if got := slashNames(slashCommandsFor("")); !slices.Equal(got, want) {
		t.Fatalf("commands without a thread = %v, want %v", got, want)
	}
	if got := matchDirectSlashCommands(slashCommandsFor(""), "detach"); len(got) != 0 {
		t.Fatalf("/detach offered without a thread: %v", slashNames(got))
	}

	all := slashNames(slashCommandsFor("thread"))
	if len(all) != len(directSlashCommands) || !slices.Contains(all, "/detach") {
		t.Fatalf("commands with a thread = %v, want the full catalog", all)
	}
}
