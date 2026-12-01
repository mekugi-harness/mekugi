//go:build darwin

package launch

import (
	"errors"
	"strings"
	"syscall"

	"golang.org/x/sys/unix"
)

func readProcessIdentity(pid int) (daemonProcessIdentity, bool, error) {
	if pid <= 0 {
		return daemonProcessIdentity{}, false, nil
	}
	matches, err := unix.SysctlKinfoProcSlice("kern.proc.pid", pid)
	if errors.Is(err, syscall.ESRCH) || errors.Is(err, syscall.ENOENT) {
		return daemonProcessIdentity{}, false, nil
	}
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	// SZOMB == 5 on Darwin (sys/proc.h).
	if len(matches) == 0 || matches[0].Proc.P_stat == 5 {
		return daemonProcessIdentity{}, false, nil
	}
	bootID, err := unix.Sysctl("kern.bootsessionuuid")
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	return daemonProcessIdentity{
		BootID:    strings.TrimSpace(bootID),
		StartSec:  matches[0].Proc.P_starttime.Sec,
		StartUsec: int64(matches[0].Proc.P_starttime.Usec),
	}, true, nil
}

func matchesProcessIdentity(pid int, expected daemonProcessIdentity) (bool, error) {
	if pid <= 0 || !expected.valid() {
		return false, nil
	}
	actual, alive, err := readProcessIdentity(pid)
	if err != nil || !alive {
		return false, err
	}
	return actual.BootID == expected.BootID &&
		actual.StartSec == expected.StartSec &&
		actual.StartUsec == expected.StartUsec, nil
}
