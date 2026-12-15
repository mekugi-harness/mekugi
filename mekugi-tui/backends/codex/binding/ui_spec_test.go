package binding

import (
	"encoding/json/jsontext"
	"testing"
)

func TestDecodeUISpec(t *testing.T) {
	if DecodeUISpec(nil) != nil || DecodeUISpec(jsontext.Value("null")) != nil {
		t.Fatal("absent attachment became visible")
	}
	spec := DecodeUISpec(jsontext.Value(`{"version":1,"root":"root","elements":{
		"root":{"type":"Stack","children":["chart","grid","info"],"props":{}},
		"chart":{"type":"Chart","props":{"rows":{"future":true},"title":"Latency"}},
		"grid":{"type":"Table","props":{"columns":["Build"],"rows":[["OK"]]}},
		"info":{"type":"KeyValue","props":{"rows":[{"key":"Region","value":"East"}]}}
	}}`))
	if spec == nil || len(spec.Elements) != 4 || spec.Elements["chart"].Props.Title != "Latency" {
		t.Fatalf("unfamiliar props damaged the spec: %+v", spec)
	}
	if got := spec.Elements["grid"].Props.Rows; len(got) != 1 || len(got[0].Cells) != 1 || got[0].Cells[0] != "OK" {
		t.Fatalf("table: %+v", got)
	}
	if got := spec.Elements["info"].Props.Rows; len(got) != 1 || got[0].Key != "Region" || got[0].Value != "East" {
		t.Fatalf("key-value: %+v", got)
	}
	if got := DecodeUISpec(jsontext.Value(`{"elements":[],"fallbackText":"Raw edit"}`)); got == nil || got.FallbackText != "Raw edit" {
		t.Fatalf("malformed fallback: %+v", got)
	}
}
