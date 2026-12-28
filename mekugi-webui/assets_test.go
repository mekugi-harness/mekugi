package webui

import (
	"bytes"
	json "encoding/json/v2"
	"io"
	"io/fs"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/fstest"
)

func TestAssetsOnlyHost(t *testing.T) {
	server := httptest.NewServer(assetHandler{assets: fstest.MapFS{
		"index.html":           {Data: []byte("<!doctype html><title>Mekugi</title>")},
		"manifest.webmanifest": {Data: []byte(`{"name":"Mekugi"}`)},
		"assets/app-1234.js":   {Data: []byte("console.log('bundle')")},
		"assets/app-1234.css":  {Data: []byte("body { color: black }")},
	}})
	t.Cleanup(server.Close)
	for _, test := range []struct {
		method, path, body string
		status             int
		immutable          bool
	}{
		{http.MethodGet, "/", "<!doctype html>", http.StatusOK, false},
		{http.MethodHead, "/", "", http.StatusOK, false},
		{http.MethodGet, "/manifest.webmanifest", `"name":"Mekugi"`, http.StatusOK, false},
		{http.MethodHead, "/manifest.webmanifest", "", http.StatusOK, false},
		{http.MethodGet, "/assets/app-1234.js", "console.log", http.StatusOK, true},
		{http.MethodHead, "/assets/app-1234.css", "", http.StatusOK, true},
		{http.MethodGet, "/assets/", "404", http.StatusNotFound, false},
		{http.MethodGet, "/assets/missing.js", "404", http.StatusNotFound, false},
		{http.MethodGet, "/api/sessions", "404", http.StatusNotFound, false},
		{http.MethodPost, "/api/sessions", "Method not allowed", http.StatusMethodNotAllowed, false},
	} {
		t.Run(test.method+test.path, func(t *testing.T) {
			request, err := http.NewRequestWithContext(t.Context(), test.method, server.URL+test.path, nil)
			if err != nil {
				t.Fatal(err)
			}
			response, err := server.Client().Do(request)
			if err != nil {
				t.Fatal(err)
			}
			defer response.Body.Close()
			body, err := io.ReadAll(response.Body)
			if err != nil {
				t.Fatal(err)
			}
			if response.StatusCode != test.status || !strings.Contains(string(body), test.body) || (test.method == http.MethodHead && len(body) != 0) {
				t.Fatalf("response = %d %q", response.StatusCode, body)
			}
			cache := "no-cache"
			if test.immutable {
				cache = "public, max-age=31536000, immutable"
			}
			if response.Header.Get("Cache-Control") != cache {
				t.Fatalf("cache = %q", response.Header.Get("Cache-Control"))
			}
			if response.Header.Get("Set-Cookie") != "" || response.Header.Get("Access-Control-Allow-Origin") != "" {
				t.Fatal("asset host added credentials or API cross-origin admission")
			}
			policy := response.Header.Get("Content-Security-Policy")
			if test.path == "/manifest.webmanifest" && response.Header.Get("Content-Type") != "application/manifest+json" {
				t.Fatalf("manifest type = %q", response.Header.Get("Content-Type"))
			}
			if !strings.Contains(policy, "manifest-src 'self'") {
				t.Fatalf("CSP blocks install manifest: %s", policy)
			}
			for _, directive := range []string{"img-src 'self' data: blob:", "media-src data: blob:", "script-src 'self'", "style-src 'self' 'unsafe-inline'", "connect-src http: https: ws: wss:", "frame-ancestors 'none'", "object-src 'none'", "base-uri 'none'"} {
				if !strings.Contains(policy, directive) {
					t.Errorf("CSP omits %q: %s", directive, policy)
				}
			}
		})
	}
}

// The CSP permits only same-origin fonts, so the build must not inline any.
func TestBuiltAssetsKeepFontsSameOrigin(t *testing.T) {
	assets, _ := fs.Sub(dist, "dist/app")
	if _, err := fs.Stat(assets, "index.html"); err != nil {
		t.Skip("run just webui to check built assets")
	}
	if !strings.Contains(contentPolicy, "font-src 'self';") {
		t.Fatalf("font policy changed; revisit this check: %s", contentPolicy)
	}
	err := fs.WalkDir(assets, ".", func(name string, entry fs.DirEntry, err error) error {
		if err != nil || entry.IsDir() || !strings.HasSuffix(name, ".css") && !strings.HasSuffix(name, ".js") {
			return err
		}
		data, err := fs.ReadFile(assets, name)
		if err != nil {
			return err
		}
		if strings.Contains(string(data), "data:font/") {
			t.Errorf("%s inlines a font the CSP blocks", name)
		}
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
}

func TestMissingAssets(t *testing.T) {
	response := httptest.NewRecorder()
	assetHandler{assets: fstest.MapFS{}}.ServeHTTP(response, httptest.NewRequest(http.MethodGet, "/", nil))
	if response.Code != http.StatusServiceUnavailable || !strings.Contains(response.Body.String(), "just webui") || response.Header().Get("Cache-Control") != "no-cache" {
		t.Fatalf("missing assets = %d %q, headers %v", response.Code, response.Body.String(), response.Header())
	}
}

func TestServerMachineStorage(t *testing.T) {
	storePath := filepath.Join(t.TempDir(), "web", "machines.json")
	server := httptest.NewServer(NewHandler(Options{MachinesFile: storePath}))
	t.Cleanup(server.Close)

	do := func(method, path, body string) (*http.Response, string) {
		t.Helper()
		var reader io.Reader
		if body != "" {
			reader = strings.NewReader(body)
		}
		req, err := http.NewRequestWithContext(t.Context(), method, server.URL+path, reader)
		if err != nil {
			t.Fatal(err)
		}
		if body != "" {
			req.Header.Set("Content-Type", "application/json")
		}
		resp, err := server.Client().Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		raw, err := io.ReadAll(resp.Body)
		if err != nil {
			t.Fatal(err)
		}
		return resp, string(raw)
	}

	resp, body := do(http.MethodGet, "/api/machines", "")
	if resp.StatusCode != http.StatusOK || resp.Header.Get("Cache-Control") != "no-store" || body != `{"machines":[]}` {
		t.Fatalf("initial GET = %d %q cache=%q", resp.StatusCode, body, resp.Header.Get("Cache-Control"))
	}

	resp, body = do(http.MethodPut, "/api/machines/arch-dev", `{"label":" arch-dev ","endpoint":"https://mekugi-connector.i.sh/","token":" secret-1 "}`)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("PUT arch-dev = %d %q", resp.StatusCode, body)
	}
	var saved Machine
	if err := json.Unmarshal([]byte(body), &saved); err != nil {
		t.Fatal(err)
	}
	if saved != (Machine{ID: "arch-dev", Label: "arch-dev", Endpoint: "https://mekugi-connector.i.sh", Token: "secret-1"}) {
		t.Fatalf("saved = %+v", saved)
	}

	info, err := os.Stat(storePath)
	if err != nil {
		t.Fatal(err)
	}
	if perm := info.Mode().Perm(); perm != 0o600 {
		t.Fatalf("machines file permissions = %04o, want 0600", perm)
	}

	// Validation rejects bad inputs without mutating saved state.
	for _, tc := range []struct {
		path string
		body string
	}{
		{"/api/machines/bad", `{"label":"","endpoint":"https://a.example","token":"tok"}`},
		{"/api/machines/bad", `{"label":"Bad","endpoint":"javascript:alert(1)","token":"tok"}`},
		{"/api/machines/bad", `{"label":"Bad","endpoint":"https://a.example?q=1","token":"tok"}`},
		{"/api/machines/bad", `{"label":"Bad","endpoint":"https://a.example","token":"has space"}`},
		{"/api/machines/bad", `{"id":"other","label":"Bad","endpoint":"https://a.example","token":"tok"}`},
	} {
		resp, _ = do(http.MethodPut, tc.path, tc.body)
		if resp.StatusCode != http.StatusBadRequest {
			t.Fatalf("PUT %s %s = %d, want 400", tc.path, tc.body, resp.StatusCode)
		}
	}

	// Method enforcement.
	resp, _ = do(http.MethodPost, "/api/machines", "{}")
	if resp.StatusCode != http.StatusMethodNotAllowed || resp.Header.Get("Allow") != "GET" {
		t.Fatalf("POST /api/machines = %d Allow=%q", resp.StatusCode, resp.Header.Get("Allow"))
	}
	resp, _ = do(http.MethodGet, "/api/machines/arch-dev", "")
	if resp.StatusCode != http.StatusMethodNotAllowed || resp.Header.Get("Allow") != "PUT, DELETE" {
		t.Fatalf("GET /api/machines/arch-dev = %d Allow=%q", resp.StatusCode, resp.Header.Get("Allow"))
	}

	// Token rotation updates in place and survives a fresh handler instance.
	resp, _ = do(http.MethodPut, "/api/machines/mac-mini", `{"label":"mac-mini","endpoint":"https://mekugi-connector-mac-mini.i.sh","token":"secret-2"}`)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("PUT mac-mini = %d", resp.StatusCode)
	}
	resp, _ = do(http.MethodPut, "/api/machines/arch-dev", `{"label":"arch-dev","endpoint":"https://mekugi-connector.i.sh","token":"secret-1b"}`)
	if resp.StatusCode != http.StatusOK {
		t.Fatalf("PUT arch-dev rotate = %d", resp.StatusCode)
	}

	restarted := httptest.NewServer(NewHandler(Options{MachinesFile: storePath}))
	t.Cleanup(restarted.Close)
	restartedResp, err := restarted.Client().Get(restarted.URL + "/api/machines")
	if err != nil {
		t.Fatal(err)
	}
	defer restartedResp.Body.Close()
	var listed machinesPayload
	if err := json.UnmarshalRead(restartedResp.Body, &listed); err != nil {
		t.Fatal(err)
	}
	if len(listed.Machines) != 2 || listed.Machines[0].ID != "arch-dev" || listed.Machines[0].Token != "secret-1b" || listed.Machines[1].ID != "mac-mini" {
		t.Fatalf("restarted list = %+v", listed.Machines)
	}

	// Delete removes the machine and persists.
	resp, _ = do(http.MethodDelete, "/api/machines/arch-dev", "")
	if resp.StatusCode != http.StatusNoContent {
		t.Fatalf("DELETE arch-dev = %d", resp.StatusCode)
	}
	resp, body = do(http.MethodGet, "/api/machines", "")
	if resp.StatusCode != http.StatusOK || strings.Contains(body, "arch-dev") || !strings.Contains(body, "mac-mini") {
		t.Fatalf("GET after delete = %d %q", resp.StatusCode, body)
	}

	// Corrupted file returns 500 without crashing.
	if err := os.WriteFile(storePath, []byte("{corrupt"), 0o600); err != nil {
		t.Fatal(err)
	}
	rec := httptest.NewRecorder()
	NewHandler(Options{MachinesFile: storePath}).ServeHTTP(rec, httptest.NewRequest(http.MethodGet, "/api/machines", bytes.NewReader(nil)))
	if rec.Code != http.StatusInternalServerError {
		t.Fatalf("corrupt GET = %d %q", rec.Code, rec.Body.String())
	}
}
