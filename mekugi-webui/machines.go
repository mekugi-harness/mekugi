package webui

import (
	json "encoding/json/v2"
	"errors"
	"io"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"unicode"
)

// Machine describes a saved remote connector entry hosted by mekugi web.
type Machine struct {
	ID       string `json:"id"`
	Label    string `json:"label"`
	Endpoint string `json:"endpoint"`
	Token    string `json:"token"`
}

// Options configures the web UI HTTP handler.
type Options struct {
	// MachinesFile stores saved machines as private JSON on disk.
	// When empty, machines are kept in memory for the lifetime of the handler.
	MachinesFile string
}

type machinesPayload struct {
	Machines []Machine `json:"machines"`
}

type machineStore struct {
	mu       sync.Mutex
	path     string
	machines []Machine
}

func newMachineStore(path string) *machineStore {
	return &machineStore{path: path, machines: []Machine{}}
}

func (s *machineStore) list() ([]Machine, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.path == "" {
		return slices.Clone(s.machines), nil
	}
	return s.readFileLocked()
}

func (s *machineStore) upsert(machine Machine) (Machine, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	var current []Machine
	if s.path != "" {
		var err error
		current, err = s.readFileLocked()
		if err != nil {
			return Machine{}, err
		}
	} else {
		current = slices.Clone(s.machines)
	}
	if index := slices.IndexFunc(current, func(item Machine) bool { return item.ID == machine.ID }); index >= 0 {
		current[index] = machine
	} else {
		current = append(current, machine)
	}
	if s.path != "" {
		if err := s.writeFileLocked(current); err != nil {
			return Machine{}, err
		}
	}
	s.machines = current
	return machine, nil
}

func (s *machineStore) delete(id string) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	var current []Machine
	if s.path != "" {
		var err error
		current, err = s.readFileLocked()
		if err != nil {
			return err
		}
	} else {
		current = slices.Clone(s.machines)
	}
	next := slices.DeleteFunc(current, func(item Machine) bool { return item.ID == id })
	if s.path != "" {
		if err := s.writeFileLocked(next); err != nil {
			return err
		}
	}
	s.machines = next
	return nil
}

func (s *machineStore) readFileLocked() ([]Machine, error) {
	data, err := os.ReadFile(s.path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return []Machine{}, nil
		}
		return nil, err
	}
	if len(strings.TrimSpace(string(data))) == 0 {
		return []Machine{}, nil
	}
	var payload machinesPayload
	if err := json.Unmarshal(data, &payload); err != nil {
		return nil, err
	}
	if payload.Machines == nil {
		return []Machine{}, nil
	}
	return payload.Machines, nil
}

func (s *machineStore) writeFileLocked(machines []Machine) error {
	if machines == nil {
		machines = []Machine{}
	}
	dir := filepath.Dir(s.path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	if err := os.Chmod(dir, 0o700); err != nil {
		return err
	}
	data, err := json.Marshal(machinesPayload{Machines: machines})
	if err != nil {
		return err
	}
	data = append(data, '\n')
	tmp, err := os.CreateTemp(dir, ".machines-*.tmp")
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
	if err := os.Rename(tmpPath, s.path); err != nil {
		return err
	}
	cleanup = false
	return nil
}

func validMachineID(id string) bool {
	if id == "" || id == "." || id == ".." || len(id) > 128 {
		return false
	}
	for _, r := range id {
		if r == '/' || r == '\\' || unicode.IsSpace(r) || unicode.IsControl(r) {
			return false
		}
	}
	return true
}

func validateMachine(id string, raw Machine) (Machine, error) {
	if !validMachineID(id) {
		return Machine{}, errors.New("invalid machine id")
	}
	if raw.ID != "" && raw.ID != id {
		return Machine{}, errors.New("machine id does not match path")
	}
	label := strings.TrimSpace(raw.Label)
	if label == "" {
		return Machine{}, errors.New("enter a machine label")
	}
	endpoint, err := normalizeEndpoint(raw.Endpoint)
	if err != nil {
		return Machine{}, err
	}
	token := strings.TrimSpace(raw.Token)
	if token == "" {
		return Machine{}, errors.New("enter an access token")
	}
	for _, r := range token {
		if unicode.IsSpace(r) || unicode.IsControl(r) {
			return Machine{}, errors.New("access token must not contain whitespace")
		}
	}
	return Machine{ID: id, Label: label, Endpoint: endpoint, Token: token}, nil
}

func normalizeEndpoint(raw string) (string, error) {
	trimmed := strings.TrimSpace(raw)
	parsed, err := url.Parse(trimmed)
	if err != nil || !parsed.IsAbs() || parsed.Host == "" {
		return "", errors.New("enter an absolute HTTP or HTTPS connector URL")
	}
	scheme := strings.ToLower(parsed.Scheme)
	if (scheme != "http" && scheme != "https") || parsed.User != nil || parsed.RawQuery != "" || parsed.Fragment != "" {
		return "", errors.New("use an HTTP or HTTPS connector URL without credentials, query parameters or a fragment")
	}
	parsed.Scheme = scheme
	return strings.TrimRight(parsed.String(), "/"), nil
}

func writeJSON(w http.ResponseWriter, status int, value any) {
	data, err := json.Marshal(value)
	if err != nil {
		http.Error(w, "Internal server error", http.StatusInternalServerError)
		return
	}
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_, _ = w.Write(data)
}

func (h assetHandler) serveMachines(w http.ResponseWriter, r *http.Request) {
	w.Header().Set("Cache-Control", "no-store")
	store := h.machines
	if store == nil {
		store = newMachineStore("")
	}
	if r.URL.Path == "/api/machines" {
		if r.Method != http.MethodGet {
			w.Header().Set("Allow", "GET")
			http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
			return
		}
		machines, err := store.list()
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Saved machines could not be read from the server."})
			return
		}
		if machines == nil {
			machines = []Machine{}
		}
		writeJSON(w, http.StatusOK, machinesPayload{Machines: machines})
		return
	}
	id := strings.TrimPrefix(r.URL.Path, "/api/machines/")
	if !validMachineID(id) {
		http.Error(w, "Invalid machine id", http.StatusBadRequest)
		return
	}
	switch r.Method {
	case http.MethodPut:
		body := http.MaxBytesReader(w, r.Body, 64<<10)
		data, err := io.ReadAll(body)
		if err != nil {
			http.Error(w, "Invalid request body", http.StatusBadRequest)
			return
		}
		var raw Machine
		if err := json.Unmarshal(data, &raw); err != nil {
			http.Error(w, "Invalid JSON payload", http.StatusBadRequest)
			return
		}
		machine, err := validateMachine(id, raw)
		if err != nil {
			http.Error(w, err.Error(), http.StatusBadRequest)
			return
		}
		saved, err := store.upsert(machine)
		if err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Machine changes could not be saved on the server."})
			return
		}
		writeJSON(w, http.StatusOK, saved)
	case http.MethodDelete:
		if err := store.delete(id); err != nil {
			writeJSON(w, http.StatusInternalServerError, map[string]string{"error": "Machine changes could not be saved on the server."})
			return
		}
		w.WriteHeader(http.StatusNoContent)
	default:
		w.Header().Set("Allow", "PUT, DELETE")
		http.Error(w, "Method not allowed", http.StatusMethodNotAllowed)
	}
}

