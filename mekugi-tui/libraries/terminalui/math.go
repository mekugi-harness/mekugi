package terminalui

import (
	"strings"

	"github.com/mekugi-harness/mekugi/mekugi-tui/libraries/textsanitize"
)

const mathLimit = 4096

var mathSymbols = map[string]string{
	"pi": "π", "alpha": "α", "beta": "β", "gamma": "γ", "theta": "θ", "delta": "δ", "Delta": "Δ", "lambda": "λ", "mu": "μ", "sigma": "σ", "omega": "ω",
	"cdot": "·", "times": "×", "div": "÷", "pm": "±", "le": "≤", "leq": "≤", "ge": "≥", "geq": "≥", "ne": "≠", "neq": "≠", "approx": "≈", "infty": "∞", "to": "→", "sum": "∑",
}

// MathText translates only notation we can represent unambiguously in a
// terminal. Unsupported TeX stays intact rather than losing part of a formula.
func MathText(tex string) string {
	tex = strings.TrimSpace(textsanitize.Safe(tex, false))
	if len(tex) > mathLimit {
		return tex
	}
	var out strings.Builder
	for i := 0; i < len(tex); {
		c := tex[i]
		i++
		switch c {
		case '\\':
			start := i
			for i < len(tex) && (tex[i] >= 'a' && tex[i] <= 'z' || tex[i] >= 'A' && tex[i] <= 'Z') {
				i++
			}
			symbol, ok := mathSymbols[tex[start:i]]
			if !ok {
				return tex
			}
			out.WriteString(symbol)
		case '^', '_':
			if i == len(tex) {
				return tex
			}
			digits := "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻"
			if c == '_' {
				digits = "₀₁₂₃₄₅₆₇₈₉₊₋"
			}
			end := i + 1
			group := tex[i] == '{'
			if group {
				i++
				stop := strings.IndexByte(tex[i:], '}')
				if stop <= 0 {
					return tex
				}
				end = i + stop
			}
			for ; i < end; i++ {
				at := strings.IndexByte("0123456789+-", tex[i])
				if at < 0 {
					return tex
				}
				out.WriteRune([]rune(digits)[at])
			}
			if group {
				i++
			}
		case '{', '}':
			return tex
		default:
			out.WriteByte(c)
		}
	}
	return out.String()
}

// Called from the same positions in the painter and its copy projection,
// after code spans and links have had a chance to consume their entire text.
func (p *Painter) mathSpan(line string, pos int) (string, int) {
	if !p.answerMath || line[pos] != '$' || pos > 0 && (line[pos-1] == '\\' || line[pos-1] == '$') {
		return "", 0
	}
	start := pos + 1
	display := start < len(line) && line[start] == '$'
	if display {
		start++
	} else if start >= len(line) || line[start] == ' ' || line[start] == '\t' {
		return "", 0
	}
	for end := start; end < len(line) && end-start <= mathLimit; end++ {
		if line[end] == '\\' {
			end++
			continue
		}
		if line[end] != '$' {
			continue
		}
		next := end + 1
		if display {
			if next >= len(line) || line[next] != '$' {
				return "", 0
			}
			next++
		} else if line[end-1] == ' ' || line[end-1] == '\t' || next < len(line) && (line[next] == '$' || line[next] >= '0' && line[next] <= '9') {
			return "", 0
		}
		if tex := strings.TrimSpace(line[start:end]); tex != "" {
			return MathText(tex), next
		}
		return "", 0
	}
	// A price or a shell variable is not an unfinished equation.
	tail := line[start:]
	if p.StreamingAnswer && len(tail) <= mathLimit && strings.HasSuffix(p.mathTail, line[pos:]) &&
		(display || strings.HasPrefix(tail, "\\") || len(tail) > 0 && (tail[0] >= 'a' && tail[0] <= 'z' || tail[0] >= 'A' && tail[0] <= 'Z') && (len(tail) == 1 || strings.ContainsRune(" =^_+*/-", rune(tail[1])))) {
		return "…", len(line)
	}
	return "", 0
}

func (p *Painter) displayMath(source []string) (string, int) {
	for end, size := 1, 0; end < len(source); end++ {
		line := strings.TrimSpace(source[end])
		if line == "$$" {
			return MathText(strings.Join(source[1:end], " ")), end + 1
		}
		size += len(source[end]) + 1
		if size > mathLimit || strings.HasPrefix(line, "```") || strings.HasPrefix(line, "~~~") {
			return "", 0
		}
	}
	if p.StreamingAnswer {
		return "…", len(source)
	}
	return "", 0
}
