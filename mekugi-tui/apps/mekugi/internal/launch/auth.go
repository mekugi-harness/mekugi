package launch

import (
	"context"
	"encoding/json/jsontext"
	json "encoding/json/v2"
	"errors"
	"fmt"
	"io"
	"net"
	"os"
	"os/exec"
	"syscall"
	"time"

	"github.com/mekugi-harness/mekugi/mekugi-tui/backends/codex/appserver"
	"golang.org/x/sys/unix"
)

func runAuth(ctx context.Context, args []string) int {
	path, err := invocationExecutable("mekugi-app-server", os.Environ(), "")
	if err == nil {
		cmd := exec.CommandContext(ctx, path, append([]string{"--auth"}, args...)...)
		cmd.Stdin, cmd.Stderr = os.Stdin, os.Stderr
		err = invokeAuth(ctx, cmd)
	}
	if err == nil {
		return 0
	}
	var exit *exec.ExitError
	if errors.As(err, &exit) && exit.ExitCode() > 0 {
		return exit.ExitCode()
	}
	fmt.Fprintln(os.Stderr, "mekugi auth:", err)
	return 1
}

// Rust owns parsing, terminal I/O and the login lifecycle. Its stdout is
// a private duplex RPC stream so even piped secrets stay off argv.
func invokeAuth(ctx context.Context, cmd *exec.Cmd) error {
	syscall.ForkLock.RLock()
	pair, err := unix.Socketpair(unix.AF_UNIX, unix.SOCK_STREAM, 0)
	if err == nil {
		unix.CloseOnExec(pair[0])
		unix.CloseOnExec(pair[1])
	}
	syscall.ForkLock.RUnlock()
	if err != nil {
		return err
	}
	parent := os.NewFile(uintptr(pair[0]), "auth-launcher")
	child := os.NewFile(uintptr(pair[1]), "auth-native")
	conn, err := net.FileConn(parent)
	parent.Close()
	if err != nil {
		child.Close()
		return err
	}
	cmd.Stdout = child
	cmd.Cancel = func() error { return cmd.Process.Signal(syscall.SIGTERM) }
	cmd.WaitDelay = 5 * time.Second
	err = cmd.Start()
	child.Close()
	if err != nil {
		conn.Close()
		return err
	}
	// Keep the RPC stream live across Ctrl-C until Rust cancels its login.
	transport, stop := context.WithCancel(context.WithoutCancel(ctx))
	done := make(chan error, 1)
	go func() {
		done <- relayAuth(transport, conn)
		conn.Close()
	}()
	err = cmd.Wait()
	stop()
	conn.Close()
	if relayErr := <-done; relayErr != nil && !errors.Is(relayErr, net.ErrClosed) {
		return relayErr
	}
	return err
}

func relayAuth(ctx context.Context, conn net.Conn) error {
	decoder := jsontext.NewDecoder(conn)
	var request appserver.Message
	// Help and invalid input must not start a daemon.
	if err := json.UnmarshalDecode(decoder, &request); err != nil {
		if errors.Is(err, io.EOF) {
			return nil
		}
		return err
	}
	socket, err := nativeAppServerSocketPath()
	if err != nil {
		return err
	}
	notice, err := ensureNativeServer(ctx, socket)
	if err != nil {
		return err
	}
	if notice != "" {
		fmt.Fprintln(os.Stderr, notice)
	}
	wire, err := dialNativeAppServer(ctx, socket)
	if err != nil {
		return err
	}
	defer wire.Close()
	encoder := jsontext.NewEncoder(conn)
	reply := appserver.Message{ID: request.ID}
	switch request.Method {
	case "account/read":
		err = wire.Call(ctx, "account/read", request.Params, &reply.Result)
	case "account/logout":
		err = wire.Call(ctx, "account/logout", nil, &reply.Result)
	case "account/login/start":
		err = wire.Call(ctx, "account/login/start", request.Params, &reply.Result)
	default:
		return errors.New("unexpected auth RPC")
	}
	if err != nil {
		var rpc *nativeAppServerRPCError
		if !errors.As(err, &rpc) {
			return err
		}
		reply.Error = &appserver.Error{Code: rpc.Code, Message: rpc.Message}
	}
	if err := json.MarshalEncode(encoder, reply); err != nil || reply.Error != nil || request.Method != "account/login/start" {
		return err
	}

	// Only cancellation can follow start. Deliver queued completions after
	// the start reply so even immediate logins can be correlated in Rust.
	var cancel appserver.Message
	read := make(chan error, 1)
	go func() { read <- json.UnmarshalDecode(decoder, &cancel) }()
	for {
		select {
		case err := <-read:
			if errors.Is(err, io.EOF) {
				return nil
			}
			if err != nil {
				return err
			}
			if cancel.Method != "account/login/cancel" {
				return errors.New("unexpected auth follow-up")
			}
			reply = appserver.Message{ID: cancel.ID}
			if err := wire.Call(ctx, "account/login/cancel", cancel.Params, &reply.Result); err != nil {
				return err
			}
			return json.MarshalEncode(encoder, reply)
		case event, ok := <-wire.Events():
			if !ok {
				return wire.readError()
			}
			if event.Method == "account/login/completed" {
				if err := json.MarshalEncode(encoder, event); err != nil {
					return err
				}
			}
		case <-ctx.Done():
			return nil
		}
	}
}
