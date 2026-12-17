package attachments

import (
	"strconv"
	"strings"
	"unicode"
)

// FormatPathReference formats path as an @path reference accepted by native context_sources.
func FormatPathReference(path string) string {
	if path != "" && strings.IndexFunc(path, unicode.IsSpace) < 0 &&
		!strings.ContainsAny(path, "'\"`()[]{}<>;,#") &&
		!strings.ContainsRune(".,:!?", rune(path[len(path)-1])) {
		return "@" + path
	}
	if !strings.ContainsRune(path, '\'') {
		return "@'" + path + "'"
	}
	return "@" + strconv.Quote(path)
}
