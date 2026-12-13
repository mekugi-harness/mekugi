//go:build linux

package launch

import (
	"os"
	"syscall"
	"testing"
)

func TestLinuxProcessStatGone(t *testing.T) {
	for _, tc := range []struct {
		op   string
		err  syscall.Errno
		gone bool
	}{
		{"open", syscall.ENOENT, true},
		{"read", syscall.ESRCH, true},
		{"open", syscall.EACCES, false},
		{"read", syscall.EPERM, false},
		{"read", syscall.EIO, false},
	} {
		err := &os.PathError{Op: tc.op, Path: "/proc/123/stat", Err: tc.err}
		if got := linuxProcessStatGone(err); got != tc.gone {
			t.Errorf("linuxProcessStatGone(%v) = %t, want %t", err, got, tc.gone)
		}
	}
}
