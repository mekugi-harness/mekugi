package binding

import (
	"encoding/json/jsontext"
	json "encoding/json/v2"
)

// Source: apps/mekugi/internal/router/app_server_events.go:84:89@[eaad597b] appServerCommandAction.
type CommandAction struct {
	Type    string `json:"type"`
	Command string `json:"command"`
	Path    string `json:"path"`
	Query   string `json:"query"`
}

// Source: apps/mekugi/internal/router/app_server_events.go:91:104@[eaad597b] appServerThreadInfo.
type ThreadInfo struct {
	Model                *string        `json:"model"`
	ReasoningEffort      *string        `json:"reasoningEffort"`
	ServiceTier          *string        `json:"serviceTier"`
	ContextTokens        *uint64        `json:"contextTokens"`
	ContextWindow        *uint64        `json:"contextWindow"`
	CompletedCompactions *uint64        `json:"completedCompactions"`
	AgentStatus          jsontext.Value `json:"agentStatus"`
	CanAcceptDirectInput *bool          `json:"canAcceptDirectInput"`
	Source               jsontext.Value `json:"source"`
	HistoryMode          string         `json:"historyMode"`
	SessionID            string         `json:"sessionId"`
	ThreadSource         string         `json:"threadSource"`
	Name                 string         `json:"name"`
	ID                   string         `json:"id"`
	ParentThreadID       string         `json:"parentThreadId"`
	AgentNickname        string         `json:"agentNickname"`
	AgentRole            string         `json:"agentRole"`
	Cwd                  string         `json:"cwd"`
	Path                 string         `json:"path"`
	CreatedAt            int64          `json:"createdAt"`
	UpdatedAt            int64          `json:"updatedAt"`
}

// AgentState decodes the stock native AgentStatus union without retaining its payload.
func (t ThreadInfo) AgentState() string {
	var state string
	if t.AgentStatus.Kind() == '"' {
		_ = json.Unmarshal(t.AgentStatus, &state)
	} else if t.AgentStatus.Kind() == '{' {
		var variants map[string]jsontext.Value
		if json.Unmarshal(t.AgentStatus, &variants) == nil && len(variants) == 1 {
			for name := range variants {
				state = name
			}
		}
	}
	return state
}

type threadSourceWire struct {
	SubAgent struct {
		Spawn struct {
			Path string `json:"agent_path"`
		} `json:"thread_spawn"`
	} `json:"subAgent"`
}

// AgentPath reads native spawn metadata rather than a presentation alias.
func (t ThreadInfo) AgentPath() string {
	if t.ParentThreadID == "" {
		return "/root"
	}
	var source threadSourceWire
	if json.Unmarshal(t.Source, &source) != nil {
		return ""
	}
	return source.SubAgent.Spawn.Path
}
