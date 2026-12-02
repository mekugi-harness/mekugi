package pathdisplay

import (
	"fmt"
	"math/rand/v2"
	"path/filepath"
	"strings"
	"testing"
)

// Property test for 78c7478a76: ForWorkspace relativizes children inside workspace,
// never strips sibling prefixes (/ws2/... for /ws), and leaves relative paths unchanged.
func TestPropForWorkspaceBoundaryInvariants(t *testing.T) {
	rng := rand.New(rand.NewPCG(0x78c7478a, 0x76000001))
	segs := []string{"alpha", "beta", "src", "pkg", "internal", "cmd", "lib"}

	for i := range 200 {
		root := "/home/user/" + segs[rng.IntN(len(segs))] + fmt.Sprintf("_%d", rng.IntN(10))
		rel := filepath.Join(segs[rng.IntN(len(segs))], fmt.Sprintf("f_%d.go", i))
		inside := filepath.Join(root, rel)
		sibling := root + "2/" + rel

		if got := ForWorkspace(root, inside); got != rel {
			t.Fatalf("case %d: ForWorkspace(%q, %q) = %q, want %q", i, root, inside, got, rel)
		}
		if got := ForWorkspace(root, sibling); got != sibling {
			t.Fatalf("case %d: sibling prefix stripped: ForWorkspace(%q, %q) = %q", i, root, sibling, got)
		}
		if got := ForWorkspace(root, rel); got != rel {
			t.Fatalf("case %d: relative path altered: ForWorkspace(%q, %q) = %q", i, root, rel, got)
		}
	}
}

// Property test for ad22e58332: AgentCanonicalName is idempotent and AgentDisplayName never
// strips non-prefix sibling names like agent:mainland/...
func TestPropAgentNameCanonicalizationInvariants(t *testing.T) {
	rng := rand.New(rand.NewPCG(0xad22e583, 0x32000001))
	parts := []string{"worker", "reviewer", "explorer", "a", "b", "sub"}

	for i := range 200 {
		depth := rng.IntN(3) + 1
		var sub []string
		for range depth {
			sub = append(sub, parts[rng.IntN(len(parts))])
		}
		rel := strings.Join(sub, "/")
		for _, form := range []string{"/root/" + rel, "agent:main/" + rel} {
			canon := AgentCanonicalName(form)
			if canon != "/root/"+rel {
				t.Fatalf("case %d: AgentCanonicalName(%q) = %q, want %q", i, form, canon, "/root/"+rel)
			}
			if AgentCanonicalName(canon) != canon {
				t.Fatalf("case %d: AgentCanonicalName not idempotent on %q", i, canon)
			}
			if got := AgentDisplayName(form); got != rel {
				t.Fatalf("case %d: AgentDisplayName(%q) = %q, want %q", i, form, got, rel)
			}
		}
		sibling := "agent:mainland/" + rel
		if got := AgentDisplayName(sibling); got != sibling {
			t.Fatalf("case %d: sibling agent prefix mangled: %q -> %q", i, sibling, got)
		}
	}
}

