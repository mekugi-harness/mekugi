// Source: apps/mekugi/cmd/mekugi/app_server.go:1:102@[ebde9ad5]
package launch

import (
	"fmt"
	"iter"
	"slices"
	"strconv"
	"strings"

	launchoptions "github.com/mekugi-harness/mekugi/mekugi-tui/apps/mekugi/internal/launch/options"
)

// Preserve supplied options after native validation, without the old resume
// command or selector. The exit renderer appends the actual current thread.
func appServerResumeArgv(executable string, routerArgs, args []string) []string {
	argv := append([]string{executable}, routerArgs...)
	if len(routerArgs) > 0 && routerArgs[len(routerArgs)-1] == "custom-provider" {
		argv = argv[:len(argv)-1]
	} else {
		argv = append(argv, "codex")
	}
	resumeSelector := false
	for i := 0; i < len(args); i++ {
		arg := args[i]
		switch {
		case arg == "resume":
			resumeSelector = true
		case resumeSelector && (arg == "--last" || !strings.HasPrefix(arg, "-")):
			resumeSelector = false
		default:
			argv = append(argv, arg)
			if arg == "-p" || arg == "--profile" || launchoptions.CodexOptionOperand(arg) {
				i++
				argv = append(argv, args[i])
			}
		}
	}
	return argv
}

// The native client deliberately rejects unmapped TUI flags. Passing them
// through to a different subcommand would silently change their meaning.
// Without --yolo, Codex's configured approval and sandbox policy applies and
// the UI answers its approval requests.
func appServerArgs(args []string) ([]string, string, bool, error) {
	_, args, err := launchoptions.ProfileSelector(args)
	if err != nil {
		return nil, "", false, err
	}
	return adaptAppServerArgs(args, interactiveServerArgs)
}

type serverArgTarget uint8

const (
	interactiveServerArgs serverArgTarget = iota
	headlessServerArgs
	headlessResumeArgs
)

func adaptAppServerArgs(args []string, target serverArgTarget) ([]string, string, bool, error) {
	var out []string
	yolo := false
	resume := ""
	resumeCommand := false
	for i := 0; i < len(args); i++ {
		arg := args[i]
		if _, n := configOverrideArg(args[i:]); n != 0 {
			if n == 1 && (arg == "-c" || arg == "--config") {
				return nil, "", false, fmt.Errorf("%s requires a value", arg)
			}
			out = append(out, args[i:i+n]...)
			i += n - 1
			continue
		}
		if target != interactiveServerArgs && arg == "--" {
			out = append(out, args[i:]...)
			break
		}
		switch arg {
		case "resume":
			if target == headlessServerArgs {
				out = append(out, arg)
				continue
			}
			if resumeCommand {
				return nil, "", false, fmt.Errorf("UI accepts only one resume command")
			}
			resumeCommand = true
		case "--last":
			if target == headlessServerArgs {
				out = append(out, arg)
				continue
			}
			if !resumeCommand || resume != "" {
				return nil, "", false, fmt.Errorf("use resume --last without a thread ID")
			}
			resume = "--last"
		case "--yolo", "--dangerously-bypass-approvals-and-sandbox":
			yolo = true
		case "--enable", "--disable":
			if i+1 == len(args) || args[i+1] == "" || strings.HasPrefix(args[i+1], "-") {
				return nil, "", false, fmt.Errorf("%s requires a feature", arg)
			}
			i++
			// Retain toggles until the final native command is assembled so they
			// keep precedence over all configuration overrides.
			out = append(out, arg, args[i])
		case "-m", "--model":
			if i+1 == len(args) {
				return nil, "", false, fmt.Errorf("%s requires a value", arg)
			}
			i++
			out = append(out, "-c", "model="+strconv.Quote(args[i]))
		default:
			if flag, feature, ok := strings.Cut(arg, "="); ok && (flag == "--enable" || flag == "--disable") {
				if feature == "" {
					return nil, "", false, fmt.Errorf("%s requires a feature", flag)
				}
				out = append(out, arg)
			} else if flag, model, ok := strings.Cut(arg, "="); ok && (flag == "-m" || flag == "--model") {
				if model == "" {
					return nil, "", false, fmt.Errorf("%s requires a value", flag)
				}
				out = append(out, "-c", "model="+strconv.Quote(model))
			} else if resumeCommand && resume == "" && !strings.HasPrefix(arg, "-") && strings.TrimSpace(arg) != "" {
				resume = arg
			} else if target != interactiveServerArgs {
				out = append(out, arg)
			} else {
				return nil, "", false, fmt.Errorf("unsupported interactive argument %q; the UI uses per-thread settings on the shared app server", arg)
			}
		}
	}
	if resumeCommand && resume == "" {
		resume = "--pick" // The UI opens its session picker.
	}
	if !yolo {
		return out, resume, false, nil
	}
	return appendServerOptions(out, "-c", `approval_policy="never"`, "-c", `sandbox_mode="danger-full-access"`), resume, true, nil
}

// The standalone server accepts configuration overrides, not the Codex CLI's
// feature switches. Preserve the CLI's ordering: config, enables, then disables.
// Source: runtime/codex/codex-rs/cli/src/main.rs:989:1001@[dfb8ee6272] FeatureToggles
func nativeAppServerArgs(args []string) []string {
	out := make([]string, 0, len(args))
	var enable, disable []string
	for i := 0; i < len(args); i++ {
		arg := args[i]
		if _, n := configOverrideArg(args[i:]); n != 0 {
			out = append(out, args[i:i+n]...)
			i += n - 1
			continue
		}
		if arg == "--" {
			out = append(out, args[i:]...)
			break
		}
		flag, feature, inline := strings.Cut(arg, "=")
		if flag != "--enable" && flag != "--disable" {
			out = append(out, arg)
			continue
		}
		if !inline {
			i++
			feature = args[i]
		}
		if flag == "--enable" {
			enable = append(enable, "-c", "features."+feature+"=true")
		} else {
			disable = append(disable, "-c", "features."+feature+"=false")
		}
	}
	return appendServerOptions(out, append(enable, disable...)...)
}

// appendServerOptions inserts host-owned options before a native argv delimiter.
func appendServerOptions(args []string, options ...string) []string {
	index := slices.Index(args, "--")
	if index == -1 {
		return append(args, options...)
	}
	return slices.Insert(args, index, options...)
}

func configOverrideArg(args []string) (string, int) {
	switch arg := args[0]; {
	case arg == "-c" || arg == "--config":
		if len(args) < 2 {
			return "", 1
		}
		return args[1], 2
	case strings.HasPrefix(arg, "--config="):
		return strings.TrimPrefix(arg, "--config="), 1
	case strings.HasPrefix(arg, "-c"):
		return strings.TrimPrefix(arg[2:], "="), 1
	default:
		return "", 0
	}
}

func configOverrideValues(args []string) iter.Seq[string] {
	return func(yield func(string) bool) {
		for i := 0; i < len(args) && args[i] != "--"; i++ {
			if value, n := configOverrideArg(args[i:]); n != 0 {
				if !yield(value) {
					return
				}
				i += n - 1
			}
		}
	}
}
