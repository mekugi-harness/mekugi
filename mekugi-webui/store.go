package webui

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"unicode"
)

type collectionStore[T any] struct {
	mu      sync.Mutex
	path    string
	pattern string
	decode  func([]byte) ([]T, error)
	encode  func([]T) ([]byte, error)
	items   []T
}

func newCollectionStore[T any](
	path string,
	pattern string,
	decode func([]byte) ([]T, error),
	encode func([]T) ([]byte, error),
) *collectionStore[T] {
	return &collectionStore[T]{
		path:    path,
		pattern: pattern,
		decode:  decode,
		encode:  encode,
		items:   []T{},
	}
}

func (s *collectionStore[T]) list() ([]T, error) {
	s.mu.Lock()
	defer s.mu.Unlock()
	if s.path == "" {
		return slices.Clone(s.items), nil
	}
	return s.readFileLocked()
}

func (s *collectionStore[T]) update(mutate func([]T) []T) error {
	s.mu.Lock()
	defer s.mu.Unlock()
	var current []T
	if s.path != "" {
		var err error
		current, err = s.readFileLocked()
		if err != nil {
			return err
		}
	} else {
		current = slices.Clone(s.items)
	}
	next := mutate(current)
	if next == nil {
		next = []T{}
	}
	if s.path != "" {
		if err := s.writeFileLocked(next); err != nil {
			return err
		}
	}
	s.items = next
	return nil
}

func (s *collectionStore[T]) readFileLocked() ([]T, error) {
	data, err := os.ReadFile(s.path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			return []T{}, nil
		}
		return nil, err
	}
	if len(strings.TrimSpace(string(data))) == 0 {
		return []T{}, nil
	}
	items, err := s.decode(data)
	if err != nil {
		return nil, err
	}
	if items == nil {
		return []T{}, nil
	}
	return items, nil
}

func (s *collectionStore[T]) writeFileLocked(items []T) error {
	if items == nil {
		items = []T{}
	}
	dir := filepath.Dir(s.path)
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	data, err := s.encode(items)
	if err != nil {
		return err
	}
	data = append(data, '\n')
	tmp, err := os.CreateTemp(dir, s.pattern)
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

func validResourceID(id string, maxLen int) bool {
	if id == "" || id == "." || id == ".." || len(id) > maxLen {
		return false
	}
	for _, r := range id {
		if r == '/' || r == '\\' || unicode.IsSpace(r) || unicode.IsControl(r) {
			return false
		}
	}
	return true
}
