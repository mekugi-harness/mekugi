package presentation

import "encoding/json/jsontext"

// UISpec is the immutable flat presentation attached to one captured edit.
// State is opaque; terminal rendering never executes expressions or actions.
type UISpec struct {
	Version      int                  `json:"version"`
	Root         string               `json:"root"`
	Elements     map[string]UIElement `json:"elements"`
	State        jsontext.Value       `json:"state,omitempty"`
	FallbackText string               `json:"fallbackText,omitempty"`
}

type UIElement struct {
	Type     string   `json:"type"`
	Props    UIProps  `json:"props"`
	Children []string `json:"children,omitempty"`
}

// UIProps contains only the fields displayed by the v1 terminal catalog.
type UIProps struct {
	Title       string   `json:"title"`
	Subtitle    string   `json:"subtitle"`
	Status      string   `json:"status"`
	Tone        string   `json:"tone"`
	Badge       string   `json:"badge"`
	Direction   string   `json:"direction"`
	Gap         *int     `json:"gap"`
	Label       string   `json:"label"`
	DefaultOpen bool     `json:"defaultOpen"`
	ID          string   `json:"id"`
	Index       *int     `json:"index"`
	Detail      string   `json:"detail"`
	Body        string   `json:"body"`
	Muted       bool     `json:"muted"`
	Mono        bool     `json:"mono"`
	Columns     []string `json:"columns"`
	Rows        []UIRow  `json:"rows"`
}

// UIRow is either a KeyValue pair or a Table row of cells.
type UIRow struct {
	Key   string   `json:"key"`
	Value string   `json:"value"`
	Cells []string `json:"-"`
}
