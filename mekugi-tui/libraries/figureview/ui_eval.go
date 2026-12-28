package figureview

import (
	"math"
	"strconv"
)

// Only document data and local scalars are addressable. Callback parameters
// shadow bindings; nested collections are not part of the expression language.
type uiEval struct {
	vars        map[string]any
	origins     map[*any]int
	param       string
	item        any
	work, space int
}

// Lists are immutable for one projection. Track positions only for slots
// moved by a filter, including through later maps. Equal row values can
// still own independent disclosures and controls.
func (e *uiEval) rowIndex(items []any, i int) int {
	if pos, ok := e.origins[&items[i]]; ok {
		return pos
	}
	return i
}

func uiScalar(v any) bool {
	switch v.(type) {
	case nil, float64, string, bool:
		return true
	}
	return false
}

func uiString(v any) string {
	switch v := v.(type) {
	case string:
		return v
	case float64:
		return formatDirectNumber(v)
	case bool:
		return strconv.FormatBool(v)
	}
	return ""
}

func uiConcat(v any) string {
	if v == nil {
		return "null"
	}
	return uiString(v)
}

func uiTruthy(v any) bool {
	return v != nil && v != false && v != "" && v != float64(0)
}

// Charge aggregate results by their expanded size, not the number of references.
// A small document can otherwise double a binding at every step. Check the
// original shape too, including callbacks and branches that won't be evaluated.
func (e *uiEval) fits(v any, depth int, collection bool) bool {
	e.space -= 8
	if depth > 32 || e.space < 0 {
		return false
	}
	switch x := v.(type) {
	case string:
		e.space -= len(x)
	case []any:
		if len(x) > 256 {
			return false
		}
		for _, item := range x {
			if !e.fits(item, depth+1, collection) {
				return false
			}
		}
	case map[string]any:
		if x["op"] == "filter" || x["op"] == "map" {
			if collection {
				return false
			}
			collection = true
		}
		for k, item := range x {
			e.space -= len(k)
			if !e.fits(item, depth+1, collection) {
				return false
			}
		}
	}
	return e.space >= 0
}

func (e *uiEval) resolve(v any) (any, bool) {
	if !e.fits(v, 0, false) {
		return nil, false
	}
	out, ok := e.expr(v)
	return out, ok && e.fits(out, 0, false)
}

func (e *uiEval) expr(v any) (any, bool) {
	e.work--
	if e.work < 0 {
		return nil, false
	}
	switch x := v.(type) {
	case []any:
		items := make([]any, len(x))
		for i, item := range x {
			next, ok := e.expr(item)
			if !ok {
				return nil, false
			}
			items[i] = next
		}
		return items, true
	case map[string]any:
		if ref, found := x["ref"]; found {
			name, _ := ref.(string)
			if name != "" && name == e.param {
				return e.item, len(x) == 1
			}
			val, ok := e.vars[name]
			return val, ok && len(x) == 1
		}
		if op, found := x["op"]; found {
			name, _ := op.(string)
			args, _ := x["args"].([]any)
			if len(x) != 2 || len(args) == 0 {
				return nil, false
			}
			return e.apply(name, args)
		}
		obj := make(map[string]any, len(x))
		for key, item := range x {
			next, ok := e.expr(item)
			if !ok {
				return nil, false
			}
			obj[key] = next
		}
		return obj, true
	}
	return v, true
}

func (e *uiEval) apply(op string, args []any) (any, bool) {
	a, ok := e.expr(args[0])
	if !ok {
		return nil, false
	}
	if len(args) == 1 {
		if op == "!" {
			return !uiTruthy(a), true
		}
		x, ok := a.(float64)
		if !ok {
			return nil, false
		}
		var result float64
		switch op {
		case "abs":
			result = math.Abs(x)
		case "round":
			result = math.Floor(x + 0.5)
		case "floor":
			result = math.Floor(x)
		case "ceil":
			result = math.Ceil(x)
		case "trunc":
			result = math.Trunc(x)
		case "sqrt":
			result = math.Sqrt(x)
		default:
			return nil, false
		}
		return result, !math.IsNaN(result) && !math.IsInf(result, 0)
	}
	if len(args) == 3 {
		switch op {
		case "?:":
			if uiTruthy(a) {
				return e.expr(args[1])
			}
			return e.expr(args[2])
		case "filter", "map":
			items, ok := a.([]any)
			name, _ := args[1].(string)
			if !ok || name == "" {
				return nil, false
			}
			// Grouped bars map each row's measurements to their signs.
			if e.param != "" && !(e.param == "#row" && op == "map" && name == "#n") {
				return nil, false
			}
			outer, row := e.param, e.item
			e.param = name
			out := make([]any, 0, len(items))
			for i, item := range items {
				e.item = item
				value, ok := e.expr(args[2])
				if !ok {
					return nil, false
				}
				if op == "map" {
					item = value
				} else if !uiTruthy(value) {
					continue
				}
				at := len(out)
				out = append(out, item)
				if pos := e.rowIndex(items, i); pos != at {
					if e.origins == nil {
						e.origins = make(map[*any]int)
					}
					e.origins[&out[at]] = pos
				}
			}
			e.param, e.item = outer, row
			return out, true
		}
	}
	if len(args) != 2 {
		return nil, false
	}
	if op == "&&" || op == "||" {
		if uiTruthy(a) == (op == "||") {
			return a, true
		}
		return e.expr(args[1])
	}
	b, ok := e.expr(args[1])
	if !ok {
		return nil, false
	}
	if op == "get" {
		switch obj := a.(type) {
		case []any:
			if b == "length" {
				return float64(len(obj)), true
			}
			if index, ok := b.(float64); ok && index >= 0 && index < float64(len(obj)) && math.Trunc(index) == index {
				return obj[int(index)], true
			}
		case map[string]any:
			key, ok := b.(string)
			value, found := obj[key]
			return value, ok && found
		}
		return nil, false
	}
	if !uiScalar(a) || !uiScalar(b) {
		return nil, false
	}
	switch op {
	case "===", "!==":
		return (a == b) == (op == "==="), true
	case "+":
		_, left := a.(string)
		_, right := b.(string)
		if left || right {
			x, y := uiConcat(a), uiConcat(b)
			e.space -= len(x) + len(y)
			if e.space < 0 {
				return nil, false
			}
			return x + y, true
		}
	}
	x, xok := a.(float64)
	y, yok := b.(float64)
	if !xok || !yok {
		return nil, false
	}
	var result float64
	switch op {
	case "min":
		result = min(x, y)
	case "max":
		result = max(x, y)
	case "+":
		result = x + y
	case "-":
		result = x - y
	case "*":
		result = x * y
	case "/":
		result = x / y
	case "%":
		result = math.Mod(x, y)
	case "**":
		result = math.Pow(x, y)
	case "<":
		return x < y, true
	case ">":
		return x > y, true
	case "<=":
		return x <= y, true
	case ">=":
		return x >= y, true
	default:
		return nil, false
	}
	return result, !math.IsNaN(result) && !math.IsInf(result, 0)
}
