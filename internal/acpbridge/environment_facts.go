package acpbridge

import (
	"bytes"
	"context"
	"os/exec"
	"strings"
	"time"
)

const (
	agyEnvironmentFactsEnv = "MEKUGI_ENVIRONMENT_FACTS"
	envFactsProbeTimeout   = 4 * time.Second
)

func resolveEnvironmentFactsBin(configured string) string {
	if bin := strings.TrimSpace(configured); bin != "" {
		return bin
	}
	bin, err := exec.LookPath("mekugi-app-server")
	if err != nil {
		return ""
	}
	return bin
}

// collectEnvironmentFacts invokes `mekugi-app-server --environment-facts` for
// cwd so ACP agents reuse the Rust environment_facts implementation directly.
func collectEnvironmentFacts(ctx context.Context, binPath string, cwd string) string {
	bin := resolveEnvironmentFactsBin(binPath)
	if bin == "" || strings.TrimSpace(cwd) == "" {
		return ""
	}
	if ctx == nil {
		ctx = context.Background()
	}
	probeCtx, cancel := context.WithTimeout(ctx, envFactsProbeTimeout)
	defer cancel()

	cmd := exec.CommandContext(probeCtx, bin, "--environment-facts", "--cwd", cwd)
	var stdout bytes.Buffer
	cmd.Stdout = &stdout
	if err := cmd.Run(); err != nil {
		return ""
	}
	out := strings.TrimSpace(stdout.String())
	if !strings.HasPrefix(out, "<environment_facts>") || !strings.HasSuffix(out, "</environment_facts>") {
		return ""
	}
	return out
}
