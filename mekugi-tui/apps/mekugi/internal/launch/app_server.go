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

type appServerLaunch struct {
	args    []string
	resume  string
	yolo    bool
	cwd     string
	addDirs []string
}

// Interactive launches use thread settings on the shared server, not startup flags.
func appServerArgs(args []string) (appServerLaunch, error) {
	_, args, err := launchoptions.ProfileSelector(args)
	if err != nil {
		return appServerLaunch{}, err
	}
	return adaptAppServerArgs(args, interactiveServerArgs)
}

type serverArgTarget uint8

const (
	interactiveServerArgs serverArgTarget = iota
	headlessServerArgs
)

func adaptAppServerArgs(args []string, target serverArgTarget) (appServerLaunch, error) {
	var launch appServerLaunch
	resumeCommand := false
	for i := 0; i < len(args); i++ {
		arg := args[i]
		if _, n := configOverrideArg(args[i:]); n != 0 {
			if n == 1 && (arg == "-c" || arg == "--config") {
				return appServerLaunch{}, fmt.Errorf("%s requires a value", arg)
			}
			launch.args = append(launch.args, args[i:i+n]...)
			i += n - 1
			continue
		}
		if target != interactiveServerArgs && arg == "--" {
			launch.args = append(launch.args, args[i:]...)
			break
		}
		flag, value, inline := strings.Cut(arg, "=")
		if target == interactiveServerArgs {
			if path, attached := strings.CutPrefix(arg, "-C"); attached && path != "" {
				flag, value, inline = "-C", strings.TrimPrefix(path, "="), true
			}
			switch flag {
			case "-C", "--cd", "--add-dir":
				if !inline && i+1 < len(args) && !strings.HasPrefix(args[i+1], "-") {
					i++
					value = args[i]
				}
				if value == "" {
					return appServerLaunch{}, fmt.Errorf("%s requires a directory", flag)
				}
				if flag == "--add-dir" {
					launch.addDirs = append(launch.addDirs, value)
				} else {
					if launch.cwd != "" {
						return appServerLaunch{}, fmt.Errorf("--cd may be supplied only once")
					}
					launch.cwd = value
				}
				continue
			}
		}
		switch arg {
		case "resume":
			if resumeCommand {
				return appServerLaunch{}, fmt.Errorf("UI accepts only one resume command")
			}
			resumeCommand = true
		case "--last":
			if target == headlessServerArgs {
				return appServerLaunch{}, fmt.Errorf("headless resume requires an explicit thread ID")
			}
			if !resumeCommand || launch.resume != "" {
				return appServerLaunch{}, fmt.Errorf("use resume --last without a thread ID")
			}
			launch.resume = "--last"
		case "--yolo", "--dangerously-bypass-approvals-and-sandbox":
			launch.yolo = true
		case "--enable", "--disable":
			if i+1 == len(args) || args[i+1] == "" || strings.HasPrefix(args[i+1], "-") {
				return appServerLaunch{}, fmt.Errorf("%s requires a feature", arg)
			}
			i++
			// Retain toggles until the final native command is assembled so they
			// keep precedence over all configuration overrides.
			launch.args = append(launch.args, arg, args[i])
		case "-m", "--model":
			if i+1 == len(args) {
				return appServerLaunch{}, fmt.Errorf("%s requires a value", arg)
			}
			i++
			launch.args = append(launch.args, "-c", "model="+strconv.Quote(args[i]))
		default:
			if inline && (flag == "--enable" || flag == "--disable") {
				if value == "" {
					return appServerLaunch{}, fmt.Errorf("%s requires a feature", flag)
				}
				launch.args = append(launch.args, arg)
			} else if inline && (flag == "-m" || flag == "--model") {
				if value == "" {
					return appServerLaunch{}, fmt.Errorf("%s requires a value", flag)
				}
				launch.args = append(launch.args, "-c", "model="+strconv.Quote(value))
			} else if resumeCommand && launch.resume == "" && !strings.HasPrefix(arg, "-") && strings.TrimSpace(arg) != "" {
				launch.resume = arg
			} else if target != interactiveServerArgs {
				launch.args = append(launch.args, arg)
			} else {
				return appServerLaunch{}, fmt.Errorf("unsupported interactive argument %q; the UI uses per-thread settings on the shared app server", arg)
			}
		}
	}
	if resumeCommand && launch.resume == "" {
		if target == headlessServerArgs {
			return appServerLaunch{}, fmt.Errorf("headless resume requires an explicit thread ID")
		}
		launch.resume = "--pick" // The UI opens its session picker.
	}
	if launch.yolo {
		launch.args = appendServerOptions(launch.args, "-c", `approval_policy="never"`, "-c", `sandbox_mode="danger-full-access"`)
	}
	return launch, nil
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
