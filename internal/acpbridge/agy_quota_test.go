package acpbridge

import (
	"testing"
)

func TestParseAgyUsageJSON(t *testing.T) {
	raw := []byte(`{
		"status": "SUCCESS",
		"command": {
			"name": "usage",
			"data": {
				"groups": [
					{
						"name": "Gemini Models",
						"buckets": [
							{
								"id": "gemini-weekly",
								"name": "Weekly Limit Remaining",
								"window": "weekly",
								"remaining_fraction": 0.0077,
								"reset_time": "2026-12-29T04:33:32Z"
							},
							{
								"id": "gemini-5h",
								"name": "Five Hour Limit Remaining",
								"window": "5h",
								"remaining_fraction": 1,
								"reset_time": "2026-12-24T20:51:57Z"
							}
						]
					},
					{
						"name": "Claude and GPT models",
						"buckets": [
							{
								"id": "3p-weekly",
								"name": "Weekly Limit Remaining",
								"window": "weekly",
								"remaining_fraction": 0,
								"reset_time": "2026-12-29T14:18:53Z"
							},
							{
								"id": "3p-5h",
								"name": "Five Hour Limit Remaining",
								"window": "5h",
								"disabled": true,
								"remaining_fraction": 1
							}
						]
					}
				]
			}
		}
	}`)

	groups, err := parseAgyUsageJSON(raw)
	if err != nil {
		t.Fatalf("parseAgyUsageJSON failed: %v", err)
	}
	if len(groups) != 2 {
		t.Fatalf("got %d groups, want 2", len(groups))
	}

	g0 := groups[0]
	if g0.ID != "gemini-models" || g0.Name != "Gemini Models" {
		t.Fatalf("group 0 = %+v", g0)
	}
	if len(g0.Windows) != 2 {
		t.Fatalf("group 0 windows = %+v, want 2", g0.Windows)
	}
	if g0.Windows[0].Label != "5h" || g0.Windows[0].UsedPercent != 0 {
		t.Fatalf("group 0 window 0 = %+v, want 5h 0%%", g0.Windows[0])
	}
	if g0.Windows[1].Label != "Weekly" || g0.Windows[1].UsedPercent != 99.2 {
		t.Fatalf("group 0 window 1 = %+v, want Weekly 99.2%%", g0.Windows[1])
	}
	if g0.Windows[1].ResetsAt == nil || *g0.Windows[1].ResetsAt != 1798518812 {
		t.Fatalf("group 0 weekly resetsAt = %v", g0.Windows[1].ResetsAt)
	}

	g1 := groups[1]
	if g1.ID != "claude-and-gpt-models" || len(g1.Windows) != 1 {
		t.Fatalf("group 1 = %+v, want 1 enabled window", g1)
	}
	if g1.Windows[0].Label != "Weekly" || g1.Windows[0].UsedPercent != 100 {
		t.Fatalf("group 1 window 0 = %+v, want Weekly 100%%", g1.Windows[0])
	}
}
