// Package controlapi defines wire protocol constants, RPC envelopes,
// and peer-checked local Unix socket transport shared by the connector, ACP bridge, and TUI client.
package controlapi

import (
	"context"
	"errors"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"syscall"

	"github.com/coder/websocket"
)

const (
	ProtocolHeader  = "Mekugi-Protocol"
	ProtocolVersion = "9"
	ResourcePath    = "/api/resources/"
)

// ControlTransport connects directly to a same-user server, without a network
// proxy. Callers supply ProtocolHeader and close their transport when finished.
func ControlTransport(path string) *http.Transport {
	return &http.Transport{
		DialContext: func(ctx context.Context, _, _ string) (net.Conn, error) {
			return dialControlSocket(ctx, path)
		},
	}
}

// ControlPeerPID connects to a same-user control socket and returns the
// kernel-reported PID of the listening process.
func ControlPeerPID(ctx context.Context, path string) (int, error) {
	conn, err := dialControlSocket(ctx, path)
	if err != nil {
		return 0, err
	}
	defer conn.Close()
	_, pid, err := peerCreds(conn)
	if err != nil {
		return 0, err
	}
	if pid <= 0 {
		return 0, errors.New("control socket peer PID is unavailable")
	}
	return pid, nil
}

func dialControlSocket(ctx context.Context, path string) (net.Conn, error) {
	if !filepath.IsAbs(path) {
		return nil, errors.New("server control socket path must be absolute")
	}
	if err := private(filepath.Dir(path)); err != nil {
		return nil, err
	}
	dialPath := path
	if info, err := os.Lstat(path); err == nil && info.Mode()&os.ModeSymlink != 0 {
		resolved, err := filepath.EvalSymlinks(path)
		if err != nil {
			return nil, err
		}
		if !filepath.IsAbs(resolved) {
			return nil, errors.New("server control socket target must be absolute")
		}
		if err := private(filepath.Dir(resolved)); err != nil {
			return nil, err
		}
		dialPath = resolved
	}
	var dialer net.Dialer
	conn, err := dialer.DialContext(ctx, "unix", dialPath)
	if err != nil {
		return nil, err
	}
	if err := ownPeer(conn); err != nil {
		_ = conn.Close()
		return nil, err
	}
	return conn, nil
}

// NativeServerDisconnected identifies an unexpected or restart closure of the native WebSocket.
func NativeServerDisconnected(err error) bool {
	switch websocket.CloseStatus(err) {
	case websocket.StatusGoingAway, websocket.StatusServiceRestart, websocket.StatusAbnormalClosure:
		return true
	}
	return errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || errors.Is(err, syscall.ECONNRESET) || errors.Is(err, syscall.EPIPE)
}
