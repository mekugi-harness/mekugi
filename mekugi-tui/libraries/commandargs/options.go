package commandargs

import (
	"errors"
	"fmt"
	"regexp"
	"strconv"
	"strings"
)

// Source: internal/router/toolplugin/frontend_options.go:11:128@[e702dffa] shared command options.
const MaxOutputTokens = 15_500

const MaxTokensArgumentError = "--max-tokens requires one positive integer"

func ParseMaxTokens(value string) (int, error) {
	if value == "" || strings.Trim(value, "0123456789") != "" || strings.TrimLeft(value, "0") == "" {
		return 0, errors.New(MaxTokensArgumentError)
	}
	number, err := strconv.Atoi(strings.TrimLeft(value, "0"))
	if err != nil { // Canonical positive integers exceeding int also exceed the budget.
		return MaxOutputTokens, nil
	}
	return min(number, MaxOutputTokens), nil
}

// Expand only the next option, never operands owned by a command or -- boundary.
func ExpandMaxTokensOption(arguments []string) []string {
	if len(arguments) != 0 {
		if value, ok := strings.CutPrefix(arguments[0], "--max-tokens="); ok {
			return append([]string{"--max-tokens", value}, arguments[1:]...)
		}
	}
	return arguments
}

type ReaderOptions struct {
	Budget, Lines int
	Tail, Number  bool
}

// ParseReaderOptions removes shared reader options and retains the -- boundary
// and command-specific operands, including the value of takesValue.
// Source: plugins/common.ts:48:99@[543de4f3] readerOptions
func ParseReaderOptions(args []string, allowTail bool, defaultBudget int, takesValue string) (ReaderOptions, []string, error) {
	o := ReaderOptions{Budget: defaultBudget}
	rest := []string{}
	seenBudget := false
	for len(args) > 0 {
		args = ExpandMaxTokensOption(args)
		a := args[0]
		args = args[1:]
		if a == "--" {
			rest = append(rest, "--")
			rest = append(rest, args...)
			break
		}
		if a == "--max-tokens" || (allowTail && a == "-n") {
			name := a
			raw := ""
			if len(args) > 0 {
				raw = args[0]
				args = args[1:]
			}
			maximum := MaxOutputTokens
			if name == "-n" {
				maximum = 9007199254740991
			}
			var n int
			var err error
			if name == "-n" {
				if LineRangePattern.MatchString(raw) {
					return o, nil, fmt.Errorf("-n takes a row count, not a range; retry: mcat PATH %s", strings.ReplaceAll(raw, "-", ":"))
				}
				if raw == "" || strings.Trim(raw, "0123456789") != "" {
					err = errors.New("invalid row count")
				} else {
					n, err = strconv.Atoi(raw)
				}
				if err == nil && (n < 1 || n > maximum) {
					err = errors.New("invalid row count")
				}
			} else {
				n, err = ParseMaxTokens(raw)
			}
			if err != nil {
				if name == "--max-tokens" {
					return o, nil, errors.New(MaxTokensArgumentError)
				}
				return o, nil, fmt.Errorf("%s requires one integer from 1 to %d", name, maximum)
			}
			if name == "-n" {
				o.Lines = n
			} else {
				o.Budget = n
				seenBudget = true
			}
			continue
		}
		if allowTail && (a == "--tail" || a == "--number") {
			p := &o.Tail
			if a == "--number" {
				p = &o.Number
			}
			*p = true
			continue
		}
		rest = append(rest, a)
		if a == takesValue && len(args) > 0 {
			rest = append(rest, args[0])
			args = args[1:]
		}
	}
	if o.Tail && o.Lines == 0 && !seenBudget {
		o.Lines = 10
	}
	return o, rest, nil
}

// LineRangePattern identifies range operands before command-specific path handling.
var LineRangePattern = regexp.MustCompile(`^[0-9]+[:-][0-9]+$`)

// ParseLineRange parses canonical inclusive endpoints. Callers impose their own
// numeric ceiling; zero starts remain available for mcat's first-row convention.
func ParseLineRange(span string) (int, int, error) {
	first, last, ok := strings.Cut(strings.ReplaceAll(span, "-", ":"), ":")
	if !ok || first == "" || last == "" ||
		strings.Trim(first, "0123456789") != "" ||
		strings.Trim(last, "0123456789") != "" {
		return 0, 0, errors.New("invalid inclusive line range")
	}
	start, startErr := strconv.Atoi(first)
	end, endErr := strconv.Atoi(last)
	if startErr != nil || endErr != nil || start < 0 || end < 1 || start > end {
		return 0, 0, errors.New("invalid inclusive line range")
	}
	return start, end, nil
}
