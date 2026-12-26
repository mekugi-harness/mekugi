package acpbridge

import (
	"encoding/json/jsontext"
	"testing"
)

func TestParseGeminiAuthQuotaGroups(t *testing.T) {
	raw := jsontext.Value(`{
		"authenticated": true,
		"accounts": [
			{
				"id": "alice@example.com",
				"email": "alice@example.com",
				"connected": true,
				"usage": {
					"fiveHour": { "usedPercent": 15, "remainingPercent": 85, "resetsAt": "2026-12-25T16:00:00Z" },
					"weekly": { "remainingPercent": 72.5, "resetsAt": "2026-12-30T00:00:00Z" }
				}
			},
			{
				"id": "disconnected@example.com",
				"email": "disconnected@example.com",
				"connected": false,
				"usage": {
					"fiveHour": { "remainingPercent": 50 }
				}
			},
			{
				"id": "bob@example.com",
				"email": "bob@example.com",
				"connected": true,
				"usage": {
					"fiveHour": { "remainingPercent": 100 }
				}
			}
		]
	}`)

	groups, err := parseGeminiAuthQuotaGroups(raw)
	if err != nil {
		t.Fatalf("parseGeminiAuthQuotaGroups error: %v", err)
	}
	if len(groups) != 2 {
		t.Fatalf("got %d groups, want 2: %+v", len(groups), groups)
	}
	if groups[0].ID != "alice-example-com" || groups[0].Name != "alice@example.com" {
		t.Fatalf("unexpected group 0: %+v", groups[0])
	}
	if len(groups[0].Windows) != 2 {
		t.Fatalf("got %d windows for alice, want 2", len(groups[0].Windows))
	}
	if groups[0].Windows[0].Label != "5h" || groups[0].Windows[0].UsedPercent != 15 {
		t.Fatalf("unexpected 5h window: %+v", groups[0].Windows[0])
	}
	if groups[0].Windows[0].ResetsAt == nil || *groups[0].Windows[0].ResetsAt != 1798214400 {
		t.Fatalf("unexpected 5h resetsAt: %+v", groups[0].Windows[0].ResetsAt)
	}
	if groups[0].Windows[1].Label != "Weekly" || groups[0].Windows[1].UsedPercent != 27.5 {
		t.Fatalf("unexpected weekly window: %+v", groups[0].Windows[1])
	}
	if groups[1].ID != "bob-example-com" || len(groups[1].Windows) != 1 || groups[1].Windows[0].UsedPercent != 0 {
		t.Fatalf("unexpected group 1: %+v", groups[1])
	}
}

func TestParseGeminiAuthQuotaGroupsUnauthenticated(t *testing.T) {
	raw := jsontext.Value(`{"authenticated": false, "accounts": []}`)
	groups, err := parseGeminiAuthQuotaGroups(raw)
	if err != nil {
		t.Fatalf("unexpected error: %v", err)
	}
	if len(groups) != 0 {
		t.Fatalf("expected 0 groups, got %d", len(groups))
	}
}
