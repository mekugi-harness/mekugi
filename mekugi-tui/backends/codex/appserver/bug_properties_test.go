package appserver

import (
	"encoding/json/jsontext"
	"encoding/json/v2"
	"fmt"
	"math/rand/v2"
	"testing"
)

// Property test for aa96a5b519: explicit empty JSON RPC results ({}, [], "", null, 0, false)
// must never be dropped when marshaling Message, while an absent (nil) Result is omitted.
func TestPropPreserveEmptyRPCResults(t *testing.T) {
	rng := rand.New(rand.NewPCG(0xaa96a5b5, 0x19e7a5df))
	emptyResults := []string{"{}", "[]", "\"\"", "null", "0", "false"}

	for i := range 200 {
		id := jsontext.Value(fmt.Sprintf("%d", rng.IntN(1_000_000)+1))
		rawResult := emptyResults[rng.IntN(len(emptyResults))]
		msg := Message{
			ID:     id,
			Result: jsontext.Value(rawResult),
		}
		wire, err := json.Marshal(msg)
		if err != nil {
			t.Fatalf("case %d: marshal failed for id=%s result=%s: %v", i, id, rawResult, err)
		}
		var decoded map[string]jsontext.Value
		if err := json.Unmarshal(wire, &decoded); err != nil {
			t.Fatalf("case %d: unmarshal failed: %v", i, err)
		}
		got, ok := decoded["result"]
		if !ok {
			t.Fatalf("case %d (id=%s, result=%s): result key was dropped in wire=%s", i, id, rawResult, string(wire))
		}
		if string(got) != rawResult {
			t.Fatalf("case %d (id=%s): got result=%s, want %s", i, id, string(got), rawResult)
		}
	}
}

func TestPropAbsentRPCResultOmitted(t *testing.T) {
	rng := rand.New(rand.NewPCG(0xaa96a5b6, 0x19e7a5df))
	methods := []string{"thread/start", "thread/read", "turn/start", "thread/changes/read", "ping"}

	for i := range 200 {
		msg := Message{
			ID:     jsontext.Value(fmt.Sprintf("%d", rng.IntN(1_000_000)+1)),
			Method: methods[rng.IntN(len(methods))],
			Params: jsontext.Value("{}"),
		}
		wire, err := json.Marshal(msg)
		if err != nil {
			t.Fatalf("case %d: marshal failed: %v", i, err)
		}
		var decoded map[string]jsontext.Value
		if err := json.Unmarshal(wire, &decoded); err != nil {
			t.Fatalf("case %d: unmarshal failed: %v", i, err)
		}
		if _, hasResult := decoded["result"]; hasResult {
			t.Fatalf("case %d: absent Result unexpectedly present in wire=%s", i, string(wire))
		}
		if _, hasParams := decoded["params"]; !hasParams {
			t.Fatalf("case %d: empty Params {} was dropped in wire=%s", i, string(wire))
		}
	}
}

