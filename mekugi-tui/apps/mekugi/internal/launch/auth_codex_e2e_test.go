//go:build codex_e2e

package launch

import (
	"bytes"
	"context"
	"encoding/json/jsontext"
	"os"
	"os/exec"
	"slices"
	"strings"
	"syscall"
	"testing"
	"time"
)

func TestAuthLauncherProcess(t *testing.T) {
	if i := slices.Index(os.Args, "--"); i >= 0 && os.Getenv("MEKUGI_TEST_AUTH") == "1" {
		os.Args = append([]string{"mekugi", "auth"}, os.Args[i+1:]...)
		os.Exit(Run())
	}
}

func TestAuthNativeCodex(t *testing.T) {
	const (
		browser = `{"type":"chatgpt","loginId":"mine","authUrl":"https://example.test/signin"}`
		device  = `{"type":"chatgptDeviceCode","loginId":"mine","verificationUrl":"https://example.test/device","userCode":"ABC-123"}`
		start   = "account/login/start"
	)
	for _, tc := range []struct {
		args, method, params, result, want string
		signal                             os.Signal
		fail                               bool
	}{
		{"login", start, `{"appBrand":null,"type":"chatgpt"}`, browser, "https://example.test/signin", nil, false},
		{"login --device-auth", start, `{"type":"chatgptDeviceCode"}`, device, "https://example.test/device and enter this one-time code: ABC-123", nil, false},
		{"login --with-api-key", start, `{"apiKey":"test-secret","type":"apiKey"}`, `{"type":"apiKey"}`, "API key saved", nil, false},
		{"status", "account/read", "{}", `{"account":{"type":"chatgpt","email":"a@example.test","planType":"plus"},"requiresOpenaiAuth":true}`, "ChatGPT as a@example.test (plan: Plus)", nil, false},
		{"status", "account/read", "{}", `{"account":null,"requiresOpenaiAuth":true}`, "Not logged in", nil, true},
		{"login --with-api-key", start, `{"apiKey":"test-secret","type":"apiKey"}`, "", "API key login is disabled", nil, true},
		{"logout", "account/logout", "", "{}", "Successfully logged out", nil, false},
		{"login", start, `{"appBrand":null,"type":"chatgpt"}`, browser, "Login canceled", os.Interrupt, true},
		{"login --device-auth", start, `{"type":"chatgptDeviceCode"}`, device, "Login canceled", syscall.SIGTERM, true},
	} {
		t.Run(tc.args, func(t *testing.T) {
			t.Setenv("MEKUGI_TEST_AUTH", "1")
			t.Setenv("HOME", t.TempDir())
			t.Setenv("CODEX_HOME", shortTempDir(t))
			t.Setenv("SSH_CONNECTION", "test")
			socket, err := nativeAppServerSocketPath()
			if err != nil {
				t.Fatal(err)
			}
			peer := startMockNativeAppServer(t, socket)
			ctx, cancel := context.WithTimeout(t.Context(), 10*time.Second)
			defer cancel()
			args := append([]string{"-test.run=^TestAuthLauncherProcess$", "--"}, strings.Fields(tc.args)...)
			cmd := exec.CommandContext(ctx, os.Args[0], args...)
			cmd.Stdin = strings.NewReader(" test-secret\n")
			var output bytes.Buffer
			cmd.Stderr = &output
			started := make(chan struct{})
			release := make(chan struct{})
			interactive := tc.result == browser || tc.result == device
			peer.overrides[tc.method] = func(params jsontext.Value) any {
				if len(params) != 0 {
					if err := params.Canonicalize(); err != nil {
						t.Error(err)
					}
				}
				if string(params) != tc.params {
					t.Errorf("unexpected params: %s", params)
				}
				if interactive {
					close(started)
					select {
					case <-release:
					case <-ctx.Done():
					}
				}
				if tc.result == "" {
					return mockRPCError("API key login is disabled")
				}
				return jsontext.Value(tc.result)
			}
			peer.overrides["account/login/cancel"] = func(params jsontext.Value) any {
				if string(params) != `{"loginId":"mine"}` {
					t.Errorf("wrong cancellation: %s", params)
				}
				return jsontext.Value(`{"status":"canceled"}`)
			}
			if err := cmd.Start(); err != nil {
				t.Fatal(err)
			}
			if interactive {
				select {
				case <-started:
					if tc.signal != nil {
						if err := cmd.Process.Signal(tc.signal); err != nil {
							t.Error(err)
						}
					} else {
						// Send completion before the start reply reaches the launcher.
						peer.send(t, map[string]any{"method": "account/login/completed", "params": map[string]any{"loginId": "mine", "success": true}})
					}
				case <-ctx.Done():
					t.Error("no login request")
				}
				close(release)
			}
			err = cmd.Wait()
			if (err != nil) != tc.fail || !strings.Contains(output.String(), tc.want) || strings.Contains(output.String(), "test-secret") {
				t.Fatalf("auth: %v: %s", err, output.String())
			}
		})
	}
}
