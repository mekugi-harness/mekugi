package launch

import (
	"context"
	"errors"
	"fmt"
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionpresentation"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/pathdisplay"
	"github.com/mekugi-harness/mekugi/mekugi-tui/modules/conversation/prompt"
)

var errHookReviewPending = errors.New("review hook trust before sending input")

type directHookReview struct {
	view      prompt.ApprovalView
	key, hash string
	saving    bool
}

// Source: apps/mekugi/internal/sessioncontrol/hook_trust.go:21:80@[82c2aceebff2237a4b98fc316109999ceb5fb73a]
// HookTrustApprovals, adapted to the loaded-thread inventory.
func (c *directNativeConnection) loadHookReviews(ctx context.Context, response *directThreadStartResponse) ([]directHookReview, error) {
	if response.ModelProvider == geminiWebProvider {
		return nil, nil
	}
	thread := response.Thread.ID
	var result struct {
		Bypass bool `json:"bypassHookTrust"`
		Data   []struct {
			Cwd   string `json:"cwd"`
			Hooks []struct {
				Key         string `json:"key"`
				CurrentHash string `json:"currentHash"`
				TrustStatus string `json:"trustStatus"`
				SourcePath  string `json:"sourcePath"`
				EventName   string `json:"eventName"`
				HandlerType string `json:"handlerType"`
				Command     string `json:"command"`
				Server      string `json:"server"`
				Tool        string `json:"tool"`
				Matcher     string `json:"matcher"`
				Enabled     bool   `json:"enabled"`
			} `json:"hooks"`
		} `json:"data"`
	}
	if err := c.wire.Call(ctx, "hooks/list", map[string]string{"threadId": thread}, &result); err != nil {
		return nil, fmt.Errorf("check hook trust: %w", err)
	}
	if result.Bypass {
		return nil, nil
	}
	var reviews []directHookReview
	for _, entry := range result.Data {
		for _, hook := range entry.Hooks {
			if hook.TrustStatus != "untrusted" && hook.TrustStatus != "modified" {
				continue
			}
			if hook.Key == "" || hook.CurrentHash == "" {
				return reviews, fmt.Errorf("check hook trust: hook inventory omitted trust identity")
			}
			subject := hook.Command
			if subject == "" {
				subject = strings.TrimSpace(hook.HandlerType + " " + hook.Server + " " + hook.Tool)
			}
			details := []string{"Trust: " + hook.TrustStatus, "Source: " + pathdisplay.ForWorkspace(entry.Cwd, hook.SourcePath), "Event: " + hook.EventName}
			if hook.Matcher != "" {
				details = append(details, "Matcher: "+hook.Matcher)
			}
			if !hook.Enabled {
				details = append(details, "Disabled; trusting does not enable this hook.")
			}
			details = append(details, "Hooks can execute commands. Trust only hooks you have reviewed.")
			reviews = append(reviews, directHookReview{
				key: hook.Key, hash: hook.CurrentHash,
				view: prompt.ApprovalView{
					Thread: thread, Title: "Trust this hook?", Subject: subject, Details: details,
					Choices: []prompt.Choice{
						{ID: 0, Label: "Continue without trusting", Outcome: "Not trusted"},
						{ID: 1, Label: "Trust this hook", Approve: true, Lasting: true, Outcome: "Trusted"},
					},
				},
			})
		}
	}
	return reviews, nil
}

func (c *directNativeConnection) setHookReviewsLocked(reviews []directHookReview, err error) {
	for i := range reviews {
		reviews[i].view.ID = fmt.Sprintf("hook-trust:%d:%d", c.revision, i)
	}
	c.hookReviews = reviews
	if err != nil {
		c.setFeedbackLocked(err.Error(), true)
	}
}

func (c *directNativeConnection) decideHookReview(ctx context.Context, intent sessionpresentation.ApprovalIntent, review *directHookReview) error {
	// The caller holds c.mu and owns the current first review.
	if review.saving || intent.Choice < 0 || intent.Choice >= len(review.view.Choices) {
		c.mu.Unlock()
		return sessionpresentation.ErrStaleIntent
	}
	if review.view.Choices[intent.Choice].Approve {
		review.saving = true
		c.mu.Unlock()
		err := c.wire.Call(ctx, "hooks/trust", map[string]string{
			"threadId": review.view.Thread, "key": review.key, "currentHash": review.hash,
		}, nil)
		c.mu.Lock()
		review.saving = false
		if err != nil {
			c.mu.Unlock()
			return fmt.Errorf("save hook trust: %w", err)
		}
	}
	if len(c.hookReviews) == 0 || &c.hookReviews[0] != review {
		c.mu.Unlock()
		return nil
	}
	c.hookReviews = c.hookReviews[1:]
	var pendingPrompt string
	if len(c.hookReviews) == 0 {
		pendingPrompt, c.pendingForkPrompt = c.pendingForkPrompt, ""
	}
	c.publishLocked()
	c.mu.Unlock()
	if pendingPrompt != "" {
		return c.startInputTurn(ctx, review.view.Thread, appserver.Input(pendingPrompt))
	}
	return nil
}
