package sessionpresentation

// PanelView contains source values, never layout or a request handle.
type ContextBreakdownCategory struct {
	ID     string
	Label  string
	Tokens int64
}

type ContextBreakdownItem struct {
	Name   string
	Path   string
	Tokens int64
}

type ContextBreakdownView struct {
	Model              string
	ReasoningEffort    string
	UsedTokens         int64
	ContextWindow      int64
	AutoCompactLimit   int64
	UsageNoticePercent int64
	Estimated          bool
	Categories         []ContextBreakdownCategory
	Skills             []ContextBreakdownItem
	McpServers         []ContextBreakdownItem
	Sources            []ContextBreakdownItem
}

type PanelView struct {
	ID            uint64
	Session       bool
	Context       *ContextBreakdownView
	Fields        []StatusField
	FeatureFields []StatusField
	Workspace     string
}

// StatusField preserves numeric observations independently of formatted labels.
type StatusField struct {
	Group, Label, Value, Detail string
	Remaining                   *float64
	Alert, Path                 bool
	// Values replaces Value with one cell per column of a comparison group.
	// The group's Heading field names those columns.
	Values  []string
	Heading bool
}

type PanelActionKind uint8

const (
	_ PanelActionKind = iota
	PanelClose
	PanelRefresh
	PanelFeatures
)

type PanelAction struct {
	Version Version
	Panel   uint64
	Kind    PanelActionKind
}
