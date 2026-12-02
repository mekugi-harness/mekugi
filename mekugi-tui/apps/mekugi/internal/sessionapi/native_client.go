package sessionapi

import (
	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	changes "github.com/mekugi-harness/mekugi/mekugi-tui/modules/changehistory/presentation"
)

type NativeFailure struct {
	Status int
	Reason string
}

func (e *NativeFailure) Error() string { return e.Reason }

type NativeResult struct {
	ReviewPatch changes.FilePatch           `json:"reviewPatch,omitzero"`
	Version     sessionpresentation.Version `json:"version"`
}
