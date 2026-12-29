package launch

import (
	"cmp"
	"context"
	"errors"
	"fmt"
	"slices"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/completion"
)

type directPermissionProfile struct {
	ID      string `json:"id"`
	Extends string `json:"extends"`
}

type directDraftPermissionScope struct{ cwd, profile string }

type directDraftPermissions struct {
	initial directDraftPermissionScope
	sandbox string
	extends string
	scopes  []directDraftPermissionScope
}

func (p *directDraftPermissions) remember(next directDraftPermissionScope) {
	previous := p.initial
	if n := len(p.scopes); n > 0 {
		previous = p.scopes[n-1]
	}
	if previous == next {
		return
	}
	// Keep one entry per resolved scope, in last-selection order. Reselecting
	// a scope contributes the same read denials and makes its grants current.
	scopes := slices.Clone(p.scopes)
	if i := slices.Index(scopes, next); i >= 0 {
		scopes = slices.Delete(scopes, i, i+1)
	}
	p.scopes = append(scopes, next)
}

func (c *directNativeConnection) restoreUnsubmittedPermissions(ctx context.Context, state directReconnectState) error {
	permissions := state.draftPermissions
	if c.draftPermissions.initial != permissions.initial || c.sandboxPolicy != permissions.sandbox || c.draftPermissions.extends != permissions.extends {
		return errors.New("replacement Main's initial permission scope changed")
	}
	previous := permissions.initial
	for _, next := range permissions.scopes {
		params := map[string]any{"threadId": c.mainThread}
		if previous.cwd != next.cwd {
			params["cwd"] = next.cwd
		}
		if next.profile != "" {
			params["permissions"] = next.profile
		} else if previous.profile != "" {
			return errors.New("cannot reconstruct Main's unnamed permission profile")
		}
		if len(params) > 1 {
			if err := c.wire.Call(ctx, "thread/settings/update", params, nil); err != nil {
				return fmt.Errorf("restore Main's permission scope: %w", err)
			}
		}
		previous = next
	}
	c.draftPermissions = permissions
	return nil
}

const (
	guardOn uint64 = iota + 1
	guardOff
)

type directPermissionChange struct {
	guard                     *bool
	profile, policy, reviewer string
}

func (c *directNativeConnection) handlePermissions(ctx context.Context, mainID, args string) error {
	if mainID == "" {
		return errors.New("no active thread")
	}
	if args != "" {
		var change directPermissionChange
		for _, field := range strings.Fields(args) {
			name, value, hasValue := strings.Cut(field, "=")
			switch {
			case !strings.HasPrefix(name, "--") && !hasValue && change.profile == "":
				change.profile = name
			case name == "--approval-policy" && value != "" && change.policy == "":
				change.policy = value
			case name == "--reviewer" && value != "" && change.reviewer == "":
				change.reviewer = value
			default:
				return fmt.Errorf("invalid /permissions argument %q", field)
			}
		}
		return c.applyPermissions(ctx, mainID, change)
	}

	c.mu.Lock()
	cwd := c.workspace
	c.mu.Unlock()
	params := map[string]any{"threadId": mainID}
	var choices []completion.Choice
	for {
		var response struct {
			Data []struct {
				ID          string `json:"id"`
				Label       string `json:"label"`
				Description string `json:"description"`
				Allowed     bool   `json:"allowed"`
			} `json:"data"`
			NextCursor string `json:"nextCursor"`
		}
		if err := c.wire.Call(ctx, "permissionProfile/list", params, &response); err != nil {
			return fmt.Errorf("list permission profiles: %w", err)
		}
		for _, profile := range response.Data {
			choices = append(choices, completion.Choice{
				Name:        profile.ID,
				Display:     profile.Label,
				Description: cmp.Or(profile.Description, defaultPermissionDescription(profile.ID)),
				Unavailable: !profile.Allowed,
			})
		}
		if response.NextCursor == "" {
			break
		}
		params["cursor"] = response.NextCursor
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if mainID != c.mainThread || cwd != c.workspace {
		return sessionpresentation.ErrStaleIntent
	}
	if c.remoteWriteGuard != nil {
		choices = append(choices,
			completion.Choice{ID: guardOn, Name: "Remote write guard: on"},
			completion.Choice{ID: guardOff, Name: "Remote write guard: off", Danger: true},
		)
	}
	c.markCurrentPermissionsLocked(choices)
	if len(choices) == 0 {
		return errors.New("no permission profiles available")
	}
	c.openSettingsMenuLocked(mainID, "/permissions", choices)
	return nil
}

func (c *directNativeConnection) markCurrentPermissionsLocked(choices []completion.Choice) {
	for i, choice := range choices {
		if choice.ID == guardOn || choice.ID == guardOff {
			choices[i].Unavailable = c.remoteWriteGuard == nil
			choices[i].Current = c.remoteWriteGuard != nil && *c.remoteWriteGuard == (choice.ID == guardOn)
		} else {
			choices[i].Current = choice.Name == c.permissionProfile
		}
	}
}

func defaultPermissionDescription(id string) string {
	switch id {
	case ":read-only":
		return "Read-only; approvals apply"
	case ":workspace":
		return "Workspace; approvals apply"
	case ":danger-full-access":
		return "Unrestricted; approvals apply"
	default:
		return ""
	}
}

func isAutoReview(reviewer string) bool {
	return reviewer == "auto_review" || reviewer == "guardian_subagent"
}

func approvalModeSummary(policy, reviewer string) string {
	switch policy {
	case "never":
		return "No approvals"
	case "on-request":
		if isAutoReview(reviewer) {
			return "Auto review"
		}
		return "On request"
	case "untrusted":
		return "Untrusted"
	default:
		return policy
	}
}

func directApprovalChoicesFor(reviewer string) []completion.Choice {
	onRequestLabel := "On request"
	onRequestDesc := "Ask when a command or tool needs approval"
	if isAutoReview(reviewer) {
		onRequestLabel = "Auto review"
		onRequestDesc = "Guardian auto-reviews commands and tools needing approval"
	}
	return []completion.Choice{
		{Name: "untrusted", Display: "Untrusted", Description: "Ask before untrusted commands and tools"},
		{Name: "on-request", Display: onRequestLabel, Description: onRequestDesc},
		{Name: "never", Display: "Never", Description: "Never ask for approval; sandbox restrictions still apply", Danger: true},
	}
}

func (c *directNativeConnection) handleApprovalMode(ctx context.Context, mainID, args string) error {
	if mainID == "" {
		return errors.New("no active thread")
	}
	if args != "" {
		var change directPermissionChange
		for _, field := range strings.Fields(args) {
			name, value, hasValue := strings.Cut(field, "=")
			switch {
			case !strings.HasPrefix(name, "--") && !hasValue && change.policy == "":
				change.policy = name
			case name == "--reviewer" && value != "" && change.reviewer == "":
				change.reviewer = value
			default:
				return fmt.Errorf("invalid /approval argument %q", field)
			}
		}
		return c.applyPermissions(ctx, mainID, change)
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if mainID != c.mainThread {
		return sessionpresentation.ErrStaleIntent
	}
	choices := directApprovalChoicesFor(c.approvalsReviewer)
	c.markCurrentApprovalLocked(choices)
	c.openSettingsMenuLocked(mainID, "/approval", choices)
	return nil
}

func (c *directNativeConnection) markCurrentApprovalLocked(choices []completion.Choice) {
	for i, choice := range choices {
		choices[i].Current = choice.Name == c.approvalPolicy
	}
}

func (c *directNativeConnection) isApprovalMenuLocked() bool {
	return c.menu != nil && c.menu.Kind == sessionpresentation.MenuSettings && c.menu.Setting == "/approval"
}

// handleApprovalMenuLocked retains the chooser if Codex rejects a selection.
// handleMenu hands off the lock on entry.
func (c *directNativeConnection) handleApprovalMenuLocked(ctx context.Context, action sessionpresentation.MenuAction) error {
	menu, thread := c.menu, c.mainThread
	switch action.Kind {
	case sessionpresentation.MenuDismiss:
		c.clearMenuLocked()
		c.publishLocked()
		c.mu.Unlock()
		return nil
	case sessionpresentation.MenuAccept:
		for _, choice := range menu.Choices {
			if choice.Identity() != action.Choice || choice.Unavailable {
				continue
			}
			c.mu.Unlock()
			if err := c.applyPermissions(ctx, thread, directPermissionChange{policy: choice.Name}); err != nil {
				return err
			}
			c.mu.Lock()
			if c.menu == menu {
				c.clearMenuLocked()
				c.publishLocked()
			}
			c.mu.Unlock()
			return nil
		}
		c.mu.Unlock()
		return errors.New("that approval mode is unavailable")
	default:
		c.mu.Unlock()
		return sessionpresentation.ErrStaleIntent
	}
}

func (c *directNativeConnection) isPermissionMenuLocked() bool {
	return c.menu != nil && c.menu.Kind == sessionpresentation.MenuSettings && c.menu.Setting == "/permissions"
}

// handlePermissionMenuLocked retains the chooser if Codex rejects a selection.
// handleMenu hands off the lock on entry.
func (c *directNativeConnection) handlePermissionMenuLocked(ctx context.Context, action sessionpresentation.MenuAction) error {
	menu, thread := c.menu, c.mainThread
	switch action.Kind {
	case sessionpresentation.MenuDismiss:
		c.clearMenuLocked()
		c.publishLocked()
		c.mu.Unlock()
		return nil
	case sessionpresentation.MenuAccept:
		for _, choice := range menu.Choices {
			if choice.Identity() != action.Choice || choice.Unavailable {
				continue
			}
			change := directPermissionChange{profile: choice.Name}
			if choice.ID == guardOn || choice.ID == guardOff {
				change = directPermissionChange{guard: new(choice.ID == guardOn)}
			}
			c.mu.Unlock()
			if err := c.applyPermissions(ctx, thread, change); err != nil {
				return err
			}
			c.mu.Lock()
			if c.menu == menu {
				c.clearMenuLocked()
				c.publishLocked()
			}
			c.mu.Unlock()
			return nil
		}
		c.mu.Unlock()
		return errors.New("that permission profile is unavailable")
	default:
		c.mu.Unlock()
		return sessionpresentation.ErrStaleIntent
	}
}

func (c *directNativeConnection) applyPermissions(ctx context.Context, mainID string, change directPermissionChange) error {
	params := map[string]any{"threadId": mainID}
	if change.guard != nil {
		params["remoteWriteGuard"] = *change.guard
	}
	if change.profile != "" {
		params["permissions"] = change.profile
	}
	if change.policy != "" {
		params["approvalPolicy"] = change.policy
	}
	if change.reviewer != "" {
		params["approvalsReviewer"] = change.reviewer
	}
	if err := c.wire.Call(ctx, "thread/settings/update", params, nil); err != nil {
		return fmt.Errorf("update Main's permissions: %w", err)
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.mainThread == mainID {
		if c.unsubmittedStart != nil && change.profile != "" {
			// The RPC confirms application even when several updates were
			// coalesced into the same native settings notification.
			c.draftPermissions.remember(directDraftPermissionScope{c.workspace, change.profile})
		}
		if change.guard != nil {
			state := "off"
			if *change.guard {
				state = "on"
			}
			c.setFeedbackLocked("Remote write guard: "+state, false)
		} else if change.profile == "" && (change.policy != "" || change.reviewer != "") {
			c.setFeedbackLocked("Main's approval mode applies from the next turn", false)
		} else if c.approvalPolicy != "" && change.policy == "" {
			c.setFeedbackLocked("Main's permissions apply from the next turn (approvals: "+approvalModeSummary(c.approvalPolicy, c.approvalsReviewer)+")", false)
		} else {
			c.setFeedbackLocked("Main's permissions apply from the next turn", false)
		}
		c.publishLocked()
	}
	return nil
}
