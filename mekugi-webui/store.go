package webui

import (
	"errors"
	"os"
	"path/filepath"
	"slices"
	"strings"
	"sync"
	"time"
	"unicode"
)

type collectionStore[T any] struct {
	mu        sync.Mutex
	path      string
	pattern   string
	syncWrite bool
	decode    func([]byte) ([]T, error)
	encode    func([]T) ([]byte, error)
	items     []T
	loaded    bool
	fileInfo  os.FileInfo
	fileSize  int64
	fileMod   time.Time
}

func newCollectionStore[T any](
	path string,
	pattern string,
	syncWrite bool,
	decode func([]byte) ([]T, error),
	encode func([]T) ([]byte, error),
) *collectionStore[T] {
	return &collectionStore[T]{
		path:      path,
		pattern:   pattern,
		syncWrite: syncWrite,
		decode:    decode,
		encode:    encode,
		items:     []T{},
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

func (s *collectionStore[T]) update(mutate func([]T) ([]T, bool)) error {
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
	next, changed := mutate(current)
	if !changed {
		return nil
	}
	if next == nil {
		next = []T{}
	}
	if s.path != "" {
		if err := s.writeFileLocked(next); err != nil {
			return err
		}
	}
	s.items = slices.Clone(next)
	return nil
}

func (s *collectionStore[T]) readFileLocked() ([]T, error) {
	info, err := os.Stat(s.path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			s.loaded = false
			s.items = []T{}
			return []T{}, nil
		}
		return nil, err
	}
	if s.loaded && s.fileInfo != nil && os.SameFile(s.fileInfo, info) && info.Size() == s.fileSize && info.ModTime().Equal(s.fileMod) {
		return slices.Clone(s.items), nil
	}
	data, err := os.ReadFile(s.path)
	if err != nil {
		if errors.Is(err, os.ErrNotExist) {
			s.loaded = false
			s.items = []T{}
			return []T{}, nil
		}
		return nil, err
	}
	var items []T
	if len(strings.TrimSpace(string(data))) == 0 {
		items = []T{}
	} else {
		items, err = s.decode(data)
		if err != nil {
			return nil, err
		}
		if items == nil {
			items = []T{}
		}
	}
	s.items = slices.Clone(items)
	s.loaded = true
	s.fileInfo = info
	s.fileSize = info.Size()
	s.fileMod = info.ModTime()
	return items, nil
}

func (s *collectionStore[T]) writeFileLocked(items []T) error {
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
	if s.syncWrite {
		if err := tmp.Sync(); err != nil {
			_ = tmp.Close()
			return err
		}
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmpPath, s.path); err != nil {
		return err
	}
	cleanup = false
	if info, err := os.Stat(s.path); err == nil {
		s.loaded = true
		s.fileInfo = info
		s.fileSize = info.Size()
		s.fileMod = info.ModTime()
	} else {
		s.loaded = false
		s.fileInfo = nil
	}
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
