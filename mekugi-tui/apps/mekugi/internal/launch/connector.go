package launch

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/exec"
	"os/signal"
	"path/filepath"
	"slices"
	"strings"
	"syscall"
	"time"

	"github.com/mekugi-harness/mekugi/internal/acpbridge"
	"github.com/mekugi-harness/mekugi/internal/connector"
)

// RunConnector serves remote human control without acquiring session ownership.
func RunConnector(ctx context.Context, args []string, stderr io.Writer) int {
	flags := flag.NewFlagSet("connector", flag.ContinueOnError)
	flags.SetOutput(stderr)
	listen := flags.String("listen", "127.0.0.1:7778", "HTTP listen address; terminate HTTPS at a reverse proxy")
	socket := flags.String("socket", "", "private app-server control socket")
	tokenFile := flags.String("token-file", "", "private persistent bearer token file")
	gemini := flags.Bool("gemini-web", false, "enable native Gemini Web account sync and dictation")
	turnBridgeListen := flags.String("turn-bridge-listen", "", "optional private IP:PORT to supervise mekugi-app-server --turn-bridge-listen")
	turnBridgeTokenFile := flags.String("turn-bridge-token-file", "", "private token file for --turn-bridge-listen (raw token or MEKUGI_TURN_BRIDGE_TOKEN=... env file)")
	acpConfigPath := flags.String("acp-config", "", "JSON configuration file for ACP bridge agents")
	acpAgy := flags.Bool("acp-agy", true, "enable default Antigravity (agy acp --process-per-session) agent when agy is on PATH (pass --acp-agy=false to disable)")
	acpMCPURL := flags.String("acp-mcp-url", "", "optional override HTTP URL for an external mekugi-mcp server (defaults to built-in mekugi-app-server Code Mode MCP)")
	acpMCPTokenFile := flags.String("acp-mcp-token-file", "", "optional bearer token file for --acp-mcp-url")
	acpFigureDir := flags.String("acp-figure-dir", "", "override local figures directory for /api/acp/figures/")
	var origins []string
	flags.Func("origin", "allowed UI origin (repeatable)", func(value string) error {
		origins = append(origins, value)
		return nil
	})
	if err := flags.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if flags.NArg() != 0 {
		fmt.Fprintln(stderr, "mekugi connector: unexpected positional arguments")
		return 2
	}
	if (*turnBridgeListen != "") != (*turnBridgeTokenFile != "") {
		fmt.Fprintln(stderr, "mekugi connector: --turn-bridge-listen and --turn-bridge-token-file must be set together")
		return 2
	}
	if *socket == "" {
		var err error
		*socket, err = connector.NativeSocketPath()
		if err != nil {
			fmt.Fprintln(stderr, "mekugi connector: cannot locate app-server control socket")
			return 1
		}
	}
	if *tokenFile == "" {
		*tokenFile = filepath.Join(filepath.Dir(*socket), "connector", "token")
	}

	var runner string
	if *gemini {
		runner = os.Getenv("MEKUGI_GEMINI_WEB_RUNNER")
		if runner == "" {
			bin, err := invocationExecutable("mekugi-app-server", os.Environ(), "")
			if err != nil {
				fmt.Fprintln(stderr, "mekugi connector: cannot locate mekugi-app-server")
				return 1
			}
			runner = filepath.Join(filepath.Dir(bin), "gemini-web.ts")
		}
		if info, err := os.Stat(runner); !filepath.IsAbs(runner) || err != nil || !info.Mode().IsRegular() {
			fmt.Fprintln(stderr, "mekugi connector: missing Gemini Web adapter or invalid absolute path")
			return 1
		}
	}

	acpAgyExplicit := false
	flags.Visit(func(f *flag.Flag) {
		if f.Name == "acp-agy" {
			acpAgyExplicit = true
		}
	})

	acpBridge, err := buildACPBridge(*acpConfigPath, *acpAgy, acpAgyExplicit, *acpMCPURL, *acpMCPTokenFile, *acpFigureDir)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi connector:", err)
		return 1
	}

	c, err := connector.New(connector.Options{
		SocketPath:   *socket,
		TokenFile:    *tokenFile,
		Origins:      origins,
		EnsureServer: func(ctx context.Context) error { return ensureNativeServerForReconnect(ctx, *socket) },
		ACPBridge:    acpBridge,
		GeminiRunner: runner,
	})
	if err != nil {
		if acpBridge != nil {
			_ = acpBridge.Close()
		}
		fmt.Fprintln(stderr, "mekugi connector:", err)
		return 1
	}
	defer func() {
		if err := c.Close(); err != nil {
			fmt.Fprintln(stderr, "mekugi connector:", err)
		}
	}()
	var turnBridge *turnBridgeProcess
	var turnBridgeDone <-chan struct{}
	if *turnBridgeListen != "" {
		turnBridge, err = startTurnBridge(*turnBridgeListen, *turnBridgeTokenFile, stderr)
		if err != nil {
			fmt.Fprintln(stderr, "mekugi connector:", err)
			return 1
		}
		defer func() { _ = turnBridge.close() }()
		turnBridgeDone = turnBridge.done
		fmt.Fprintf(stderr, "Turn bridge listening on %s\n", turnBridge.addr)
	}

	listener, err := net.Listen("tcp", *listen)
	if err != nil {
		fmt.Fprintln(stderr, "mekugi connector: cannot listen on the requested address")
		return 1
	}
	server := &http.Server{Handler: c, ReadHeaderTimeout: 10 * time.Second}
	defer server.Close()
	rotations := make(chan os.Signal, 1)
	signal.Notify(rotations, syscall.SIGHUP)
	defer signal.Stop(rotations)
	done := make(chan error, 1)
	go func() { done <- server.Serve(listener) }()
	fmt.Fprintf(stderr, "Connector listening on %s. Token file: %s\n", listener.Addr(), *tokenFile)
	for {
		select {
		case <-ctx.Done():
			return 0
		case <-rotations:
			if err := c.Rotate(); err != nil {
				fmt.Fprintln(stderr, "mekugi connector:", err)
			} else {
				fmt.Fprintln(stderr, "Connector token rotated; previous connections closed.")
			}
		case <-turnBridgeDone:
			fmt.Fprintf(stderr, "mekugi connector: turn bridge stopped unexpectedly: %v\n", turnBridge.exitErr())
			return 1
		case <-done:
			fmt.Fprintln(stderr, "mekugi connector: HTTP listener stopped unexpectedly")
			return 1
		}
	}
}

var lookPath = exec.LookPath

func buildACPBridge(configPath string, enableAgy bool, explicitAgy bool, mcpURL, mcpTokenFile, figureDir string) (*acpbridge.Bridge, error) {
	if enableAgy && !explicitAgy {
		if _, err := lookPath("agy"); err != nil {
			enableAgy = false
		}
	}
	if configPath == "" && !enableAgy {
		return nil, nil
	}
	var cfg acpbridge.Config
	if configPath != "" {
		var err error
		cfg, err = acpbridge.LoadConfig(configPath)
		if err != nil {
			return nil, err
		}
	}
	var mcpToken string
	if mcpTokenFile != "" {
		data, err := os.ReadFile(mcpTokenFile)
		if err != nil {
			return nil, fmt.Errorf("read acp mcp token file: %w", err)
		}
		mcpToken = strings.TrimSpace(string(data))
	}
	if figureDir != "" {
		cfg.FigureDir = figureDir
	}
	if cfg.StateDir == "" {
		cfg.StateDir = acpbridge.DefaultStateDir()
	}
	if enableAgy {
		hasConfiguredAgy := slices.ContainsFunc(cfg.Agents, func(a acpbridge.AgentConfig) bool { return a.ID == "agy" })
		cwd, _ := os.Getwd()
		if !hasConfiguredAgy && strings.TrimSpace(mcpURL) == "" {
			effectiveFigureDir := cfg.FigureDir
			if effectiveFigureDir == "" {
				effectiveFigureDir = acpbridge.DefaultFigureDir()
			}
			url, token, closeFn, err := startBuiltinCodeModeMCP(effectiveFigureDir, cwd)
			if err != nil {
				return nil, err
			}
			mcpURL = url
			mcpToken = token
			prevOnClose := cfg.OnClose
			cfg.OnClose = func() error {
				err1 := closeFn()
				if prevOnClose != nil {
					if err2 := prevOnClose(); err1 == nil {
						return err2
					}
				}
				return err1
			}
		}
		if !hasConfiguredAgy {
			cfg.Agents = append(cfg.Agents, acpbridge.AgyDefaultConfig(cwd, mcpURL, mcpToken))
		}
		if strings.TrimSpace(mcpURL) != "" && cfg.FigureUpstreamURL == "" {
			cfg.FigureUpstreamURL = strings.TrimSpace(mcpURL)
			cfg.FigureUpstreamToken = mcpToken
		}
	}
	if cfg.EnvironmentFactsBin == "" {
		if bin, err := invocationExecutable("mekugi-app-server", os.Environ(), ""); err == nil {
			cfg.EnvironmentFactsBin = bin
		}
	}
	bridge, err := acpbridge.New(cfg)
	if err != nil {
		if cfg.OnClose != nil {
			_ = cfg.OnClose()
		}
		return nil, err
	}
	return bridge, nil
}
