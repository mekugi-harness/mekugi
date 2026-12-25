package launch

import (
	"encoding/json/jsontext"
	"testing"

	"github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/sessionapi"
	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
)

func TestDirectNativeTurnDeliveryUpdated(t *testing.T) {
	closed := make(chan struct{})
	close(closed)
	conn := &directNativeConnection{
		wire:       &nativeAppServerWire{closed: closed},
		ctx:        t.Context(),
		mainThread: "thr-main",
		items:      make(map[string][]*directItemRecord),
		itemsByID:  make(map[directItemKey]*directItemRecord),
		events:     make(chan sessionapi.NativeEvent, 8),
	}

	notify := func(method, params string) {
		conn.handleNotification(appserver.Message{
			Method: method,
			Params: jsontext.Value(params),
		})
	}

	// Start turn 1 and publish user message u1.
	notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-1"}}`)
	notify("item/completed", `{"threadId":"thr-main","turnId":"turn-1","item":{"id":"u1","type":"userMessage","content":[{"type":"text","text":"First prompt"}]}}`)
	u1 := conn.itemsByID[directItemKey{thread: "thr-main", item: "u1"}]
	if u1 == nil {
		t.Fatal("expected user item u1")
	}
	if u1.entry.DeliveryStatus != "" {
		t.Fatalf("initial DeliveryStatus = %q, want empty", u1.entry.DeliveryStatus)
	}
	revBefore := u1.entry.Revision

	// Unknown status and mismatched turnId/threadId are ignored.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"queued"}`)
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-other","status":"delivered"}`)
	notify("turn/delivery/updated", `{"threadId":"thr-other","turnId":"turn-1","status":"delivered"}`)
	if u1.entry.DeliveryStatus != "" {
		t.Fatalf("invalid notifications changed DeliveryStatus to %q", u1.entry.DeliveryStatus)
	}

	// delivered -> read transition updates status and bumps revision.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"delivered"}`)
	if u1.entry.DeliveryStatus != "delivered" {
		t.Fatalf("DeliveryStatus = %q, want delivered", u1.entry.DeliveryStatus)
	}
	if u1.entry.Revision <= revBefore {
		t.Fatalf("expected revision bump on delivered: before=%d after=%d", revBefore, u1.entry.Revision)
	}
	revDelivered := u1.entry.Revision

	// Duplicate delivered is a no-op.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"delivered"}`)
	if u1.entry.Revision != revDelivered {
		t.Fatalf("duplicate delivered bumped revision: %d -> %d", revDelivered, u1.entry.Revision)
	}

	// Advance delivered -> read.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"read"}`)
	if u1.entry.DeliveryStatus != "read" {
		t.Fatalf("DeliveryStatus = %q, want read", u1.entry.DeliveryStatus)
	}
	revRead := u1.entry.Revision
	if revRead <= revDelivered {
		t.Fatalf("expected revision bump on read: delivered=%d read=%d", revDelivered, revRead)
	}

	// Cannot downgrade read -> delivered.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"delivered"}`)
	if u1.entry.DeliveryStatus != "read" || u1.entry.Revision != revRead {
		t.Fatalf("read downgraded: status=%q rev=%d (want read, %d)", u1.entry.DeliveryStatus, u1.entry.Revision, revRead)
	}

	// Subsequent user message clears receipt on previous user message.
	notify("item/completed", `{"threadId":"thr-main","turnId":"turn-2","item":{"id":"u2","type":"userMessage","content":[{"type":"text","text":"Second prompt"}]}}`)
	u2 := conn.itemsByID[directItemKey{thread: "thr-main", item: "u2"}]
	if u1.entry.DeliveryStatus != "" {
		t.Fatalf("u1 DeliveryStatus not cleared on u2: got %q", u1.entry.DeliveryStatus)
	}
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-1","status":"read"}`)
	if u1.entry.DeliveryStatus != "" || u2.entry.DeliveryStatus != "" {
		t.Fatalf("stale turn-1 receipt leaked: u1=%q u2=%q", u1.entry.DeliveryStatus, u2.entry.DeliveryStatus)
	}

	// turn-2 delivered then cleared on turn/completed.
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-2","status":"delivered"}`)
	if u2.entry.DeliveryStatus != "delivered" {
		t.Fatalf("u2 DeliveryStatus = %q, want delivered", u2.entry.DeliveryStatus)
	}
	notify("turn/completed", `{"threadId":"thr-main","turn":{"id":"turn-2","status":"completed"}}`)
	if u2.entry.DeliveryStatus != "" {
		t.Fatalf("u2 DeliveryStatus not cleared on turn/completed: got %q", u2.entry.DeliveryStatus)
	}

	// turn/started for a new turn clears receipt from a prior turn.
	notify("item/completed", `{"threadId":"thr-main","turnId":"turn-3","item":{"id":"u3","type":"userMessage","content":[{"type":"text","text":"Third prompt"}]}}`)
	u3 := conn.itemsByID[directItemKey{thread: "thr-main", item: "u3"}]
	notify("turn/delivery/updated", `{"threadId":"thr-main","turnId":"turn-3","status":"delivered"}`)
	if u3.entry.DeliveryStatus != "delivered" {
		t.Fatalf("u3 DeliveryStatus = %q, want delivered", u3.entry.DeliveryStatus)
	}
	notify("turn/started", `{"threadId":"thr-main","turn":{"id":"turn-4"}}`)
	if u3.entry.DeliveryStatus != "" {
		t.Fatalf("u3 DeliveryStatus not cleared on turn/started for turn-4: got %q", u3.entry.DeliveryStatus)
	}
}
