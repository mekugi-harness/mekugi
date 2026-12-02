package presentation

import (
	"fmt"
	"math/rand/v2"
	"slices"
	"strings"
	"testing"
)

// Property test for c77aa5701c & eff3e417b3: SkillReadNames extracts deduplicated skill names
// from successful && chains of cat/mcat/skills-mgr reads, ignores flags, and never panics.
func TestPropSkillReadNamesAndChainDeduplication(t *testing.T) {
	rng := rand.New(rand.NewPCG(0xc77aa570, 0xeff3e417))
	pool := []string{"alpha", "beta", "gamma", "delta", "epsilon", "zeta"}

	for i := range 200 {
		n := rng.IntN(4) + 1
		var cmds []string
		var want []string
		for range n {
			name := pool[rng.IntN(len(pool))]
			if !slices.Contains(want, name) {
				want = append(want, name)
			}
			switch rng.IntN(3) {
			case 0:
				cmds = append(cmds, fmt.Sprintf("cat /skills/%s/SKILL.md", name))
			case 1:
				cmds = append(cmds, fmt.Sprintf("mcat /skills/%s/SKILL.md", name))
			default:
				cmds = append(cmds, fmt.Sprintf("skills-mgr get %s", name))
			}
		}
		source := strings.Join(cmds, " && ")
		got := SkillReadNames(source)
		if !slices.Equal(got, want) {
			t.Fatalf("case %d (cmd=%q): got %v, want %v", i, source, got, want)
		}
	}
}

// Property test for eff3e417b3: a semicolon sequence only confirms its last statement's skill reads
// when earlier statements return to the shell; flags to skills-mgr get are never counted as skills.
func TestPropSkillReadNamesSemicolonAndFlags(t *testing.T) {
	rng := rand.New(rand.NewPCG(0xeff3e417, 0x12345678))
	pool := []string{"one", "two", "three", "four"}

	for i := range 200 {
		first := pool[rng.IntN(len(pool))]
		last := pool[rng.IntN(len(pool))]
		cmd := fmt.Sprintf("cat /skills/%s/SKILL.md; cat /skills/%s/SKILL.md", first, last)
		got := SkillReadNames(cmd)
		if !slices.Equal(got, []string{last}) {
			t.Fatalf("case %d (cmd=%q): got %v, want [%s]", i, cmd, got, last)
		}
		flagCmd := fmt.Sprintf("skills-mgr get -%s", first)
		if gotFlag := SkillReadNames(flagCmd); len(gotFlag) != 0 {
			t.Fatalf("case %d (cmd=%q): flag counted as skill: %v", i, flagCmd, gotFlag)
		}
	}
}

