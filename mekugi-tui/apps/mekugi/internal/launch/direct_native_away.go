package launch

import "context"

type directAwayState struct {
	FamilyID     string `json:"familyId"`
	RootThreadID string `json:"rootThreadId"`
	Enabled      bool   `json:"enabled"`
	Revision     uint64 `json:"revision"`
}

type directAwayUpdate struct {
	State directAwayState `json:"state"`
}

func (c *directNativeConnection) requestAwayMode(ctx context.Context, thread, action string) error {
	var update directAwayUpdate
	if err := c.wire.Call(ctx, "thread/awayMode", map[string]string{
		"threadId": thread, "action": action,
	}, &update); err != nil {
		return err
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.mainThread == thread {
		c.applyAwayStateLocked(update.State)
	}
	return nil
}

func (c *directNativeConnection) applyAwayStateLocked(state directAwayState) {
	if state.FamilyID == "" || state == c.away ||
		(state.FamilyID == c.away.FamilyID && state.Revision < c.away.Revision) {
		return
	}
	c.away = state
	c.publishLocked()
}
