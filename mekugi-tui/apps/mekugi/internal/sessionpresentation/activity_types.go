package sessionpresentation

// AgentIdentity is a detached display fact. Aliases retain observed addresses,
// while Name is the canonical identity used for roster membership and navigation.
type AgentIdentity struct {
	Name    string   `json:"name"`
	Label   string   `json:"label"`
	Aliases []string `json:"aliases"`
}
