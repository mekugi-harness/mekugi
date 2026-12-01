package launch

import (
	json "encoding/json/v2"
	"errors"
	"io"
	"os"
	"path/filepath"
	"syscall"
)

const codeModeHostBinaryName = "codex-code-mode-host"

// daemonProcessIdentity uniquely identifies an OS process instance across PID
// reuse and host reboots.
type daemonProcessIdentity struct {
	BootID     string `json:"bootId,omitzero"`
	StartTicks uint64 `json:"startTicks,omitzero"`
	StartSec   int64  `json:"startSec,omitzero"`
	StartUsec  int64  `json:"startUsec,omitzero"`
}

func (id daemonProcessIdentity) valid() bool {
	return id.StartTicks != 0 || id.StartSec != 0 || id.StartUsec != 0
}

// daemonExecutableIdentity matches Rust's DaemonExecutableIdentity payload from
// GET /daemon/status and is also stored in socket+".pid".
type daemonExecutableIdentity struct {
	Path          string `json:"path"`
	Dev           uint64 `json:"dev,omitzero"`
	Ino           uint64 `json:"ino,omitzero"`
	Size          int64  `json:"size"`
	MtimeUnixNano int64  `json:"mtimeUnixNano"`
}

func (a *daemonExecutableIdentity) sameFile(b *daemonExecutableIdentity) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	if a.Path != b.Path {
		return false
	}
	if a.Dev != 0 || a.Ino != 0 || b.Dev != 0 || b.Ino != 0 {
		if a.Dev != b.Dev || a.Ino != b.Ino {
			return false
		}
	}
	return a.Size == b.Size && a.MtimeUnixNano == b.MtimeUnixNano
}

type daemonPIDRecord struct {
	PID                    int                       `json:"pid"`
	ProcessIdentity        *daemonProcessIdentity    `json:"processIdentity,omitzero"`
	ServerExecutable       *daemonExecutableIdentity `json:"serverExecutable,omitzero"`
	CodeModeHostExecutable *daemonExecutableIdentity `json:"codeModeHostExecutable,omitzero"`
}

func daemonPIDPath(socket string) string {
	return socket + ".pid"
}

func captureExecutableIdentity(path string) (*daemonExecutableIdentity, error) {
	resolved, err := filepath.EvalSymlinks(path)
	if err != nil {
		resolved = path
	}
	info, err := os.Stat(resolved)
	if err != nil {
		return nil, err
	}
	if info.IsDir() {
		return nil, errors.New("executable path is a directory")
	}
	id := &daemonExecutableIdentity{
		Path:          resolved,
		Size:          info.Size(),
		MtimeUnixNano: info.ModTime().UnixNano(),
	}
	if stat, ok := info.Sys().(*syscall.Stat_t); ok {
		id.Dev = uint64(stat.Dev)
		id.Ino = uint64(stat.Ino)
	}
	return id, nil
}

func resolveSiblingCodeModeHost(serverPath string) string {
	resolved, err := filepath.EvalSymlinks(serverPath)
	if err != nil {
		resolved = serverPath
	}
	parent := filepath.Dir(resolved)
	for _, candidate := range []string{
		filepath.Join(parent, "codex-resources", codeModeHostBinaryName),
		filepath.Join(parent, codeModeHostBinaryName),
	} {
		if info, err := os.Stat(candidate); err == nil && !info.IsDir() {
			return candidate
		}
	}
	return ""
}

func resolveCurrentBinaries(env []string) (serverPath string, serverID, hostID *daemonExecutableIdentity, err error) {
	serverPath, err = invocationExecutable("mekugi-app-server", env, "")
	if err != nil {
		return "", nil, nil, err
	}
	return identitiesAtServerPath(serverPath)
}

func identitiesAtServerPath(serverPath string) (string, *daemonExecutableIdentity, *daemonExecutableIdentity, error) {
	serverID, err := captureExecutableIdentity(serverPath)
	if err != nil {
		return "", nil, nil, err
	}
	var hostID *daemonExecutableIdentity
	if hostPath := resolveSiblingCodeModeHost(serverPath); hostPath != "" {
		if id, hostErr := captureExecutableIdentity(hostPath); hostErr == nil {
			hostID = id
		}
	}
	return serverPath, serverID, hostID, nil
}

func staleBinaries(runningServer, runningHost, diskServer, diskHost *daemonExecutableIdentity) []string {
	var stale []string
	if runningServer != nil && (diskServer == nil || !runningServer.sameFile(diskServer)) {
		stale = append(stale, "mekugi-app-server")
	}
	if (runningHost != nil || diskHost != nil) && !runningHost.sameFile(diskHost) {
		stale = append(stale, codeModeHostBinaryName)
	}
	return stale
}

func readDaemonPIDRecord(socket string) (*daemonPIDRecord, error) {
	path := daemonPIDPath(socket)
	file, err := os.OpenFile(path, os.O_RDONLY|syscall.O_NOFOLLOW, 0)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	defer file.Close()
	info, err := file.Stat()
	if err != nil {
		return nil, err
	}
	stat, ok := info.Sys().(*syscall.Stat_t)
	if !info.Mode().IsRegular() || !ok || int(stat.Uid) != os.Geteuid() || info.Mode().Perm()&0o077 != 0 {
		return nil, errors.New("daemon PID record must be a private regular file owned by this user")
	}
	data, err := io.ReadAll(io.LimitReader(file, 64<<10))
	if err != nil {
		return nil, err
	}
	var record daemonPIDRecord
	if err := json.Unmarshal(data, &record); err != nil {
		return nil, err
	}
	if record.PID <= 0 {
		return nil, errors.New("daemon PID record has invalid PID")
	}
	return &record, nil
}

// writeDaemonPIDRecord atomically publishes a 0600 PID record in the socket directory.
func writeDaemonPIDRecord(socket string, record daemonPIDRecord) error {
	path := daemonPIDPath(socket)
	dir := filepath.Dir(path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	data, err := json.Marshal(&record)
	if err != nil {
		return err
	}
	tmp, err := os.CreateTemp(dir, ".app-server-pid-*")
	if err != nil {
		return err
	}
	tmpPath := tmp.Name()
	cleanup := true
	defer func() {
		if cleanup {
			_ = os.Remove(tmpPath)
		}
	}()
	if err := tmp.Chmod(0o600); err != nil {
		_ = tmp.Close()
		return err
	}
	if _, err := tmp.Write(data); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmpPath, path); err != nil {
		return err
	}
	cleanup = false
	return nil
}

// removeDaemonPIDRecordIfMatches removes socket+".pid" only when its PID matches
// expectedPID (or when the file is unreadable/corrupt and expectedPID == 0).
func removeDaemonPIDRecordIfMatches(socket string, expectedPID int) {
	path := daemonPIDPath(socket)
	record, err := readDaemonPIDRecord(socket)
	if err != nil {
		if expectedPID == 0 {
			_ = os.Remove(path)
		}
		return
	}
	if record == nil {
		return
	}
	if expectedPID == 0 || record.PID == expectedPID {
		_ = os.Remove(path)
	}
}
