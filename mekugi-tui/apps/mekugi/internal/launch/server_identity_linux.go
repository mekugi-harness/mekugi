//go:build linux

package launch

import (
	"bytes"
	"errors"
	"os"
	"strconv"
	"strings"
	"syscall"
)

func readProcessIdentity(pid int) (daemonProcessIdentity, bool, error) {
	if pid <= 0 {
		return daemonProcessIdentity{}, false, nil
	}
	statData, err := os.ReadFile("/proc/" + strconv.Itoa(pid) + "/stat")
	if linuxProcessStatGone(err) {
		return daemonProcessIdentity{}, false, nil
	}
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	state, startTicks, err := parseLinuxProcStat(statData)
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	if state == "Z" || state == "X" {
		return daemonProcessIdentity{}, false, nil
	}
	bootIDBytes, err := os.ReadFile("/proc/sys/kernel/random/boot_id")
	if err != nil {
		return daemonProcessIdentity{}, false, err
	}
	return daemonProcessIdentity{
		BootID:     strings.TrimSpace(string(bootIDBytes)),
		StartTicks: startTicks,
	}, true, nil
}

func linuxProcessStatGone(err error) bool {
	// A process reaped before open gives ENOENT; one reaped between open
	// and read can give ESRCH on the already-open /proc/<pid>/stat.
	return errors.Is(err, os.ErrNotExist) || errors.Is(err, syscall.ESRCH)
}

// parseLinuxProcStat parses state and starttime (field 22) after the last ')'.
func parseLinuxProcStat(stat []byte) (state string, startTicks uint64, err error) {
	end := bytes.LastIndexByte(stat, ')')
	if end < 0 || end+1 >= len(stat) {
		return "", 0, errors.New("malformed /proc stat record")
	}
	fields := strings.Fields(string(stat[end+1:]))
	// Field 3 (state) is fields[0]; field 22 (starttime) is fields[19].
	if len(fields) <= 19 {
		return "", 0, errors.New("truncated /proc stat record")
	}
	ticks, err := strconv.ParseUint(fields[19], 10, 64)
	if err != nil {
		return "", 0, err
	}
	return fields[0], ticks, nil
}

func matchesProcessIdentity(pid int, expected daemonProcessIdentity) (bool, error) {
	if pid <= 0 || !expected.valid() {
		return false, nil
	}
	actual, alive, err := readProcessIdentity(pid)
	if err != nil || !alive {
		return false, err
	}
	return actual.BootID == expected.BootID && actual.StartTicks == expected.StartTicks, nil
}
