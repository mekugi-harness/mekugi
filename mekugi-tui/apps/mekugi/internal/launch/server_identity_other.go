//go:build !linux && !darwin

package launch

import (
	"errors"
	"syscall"
)

func readProcessIdentity(pid int) (daemonProcessIdentity, bool, error) {
	if pid <= 0 {
		return daemonProcessIdentity{}, false, nil
	}
	err := syscall.Kill(pid, 0)
	if errors.Is(err, syscall.ESRCH) {
		return daemonProcessIdentity{}, false, nil
	}
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	return daemonProcessIdentity{}, true, nil
}

func matchesProcessIdentity(pid int, _ daemonProcessIdentity) (bool, error) {
	if pid <= 0 {
		return false, nil
	}
	err := syscall.Kill(pid, 0)
	if errors.Is(err, syscall.ESRCH) {
		return false, nil
	}
	return err == nil, err
}
