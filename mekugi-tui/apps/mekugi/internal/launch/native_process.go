package launch

import "context"

// ensureNativeServer starts one detached managed native mekugi-app-server
// daemon listening on unix://PATH when absent, transparently restarts a stale
// idle managed daemon under the startup lock, or returns a human-readable
// notice when a stale daemon is busy or externally managed.
func ensureNativeServer(ctx context.Context, socket string) (string, error) {
	return ensureNativeServerWithNotice(ctx, socket)
}
