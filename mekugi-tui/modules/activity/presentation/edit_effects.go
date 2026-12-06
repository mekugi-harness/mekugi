package presentation

import "fmt"

// EditFileCount formats a file count for an activity label.
func EditFileCount(count int) string {
	if count == 1 {
		return "1 file"
	}
	return fmt.Sprintf("%d files", count)
}
