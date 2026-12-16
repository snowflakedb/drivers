//go:build linux || darwin

package coreabi

import (
	"errors"
	"fmt"
	"os"
	"syscall"

	"github.com/ebitengine/purego"
)

// openFromDisk writes the library into the first private directory that
// accepts the file, loads it, and removes the file. The loaded mapping
// outlives the file. A directory that cannot be created or written moves on
// to the next candidate; a hash mismatch or a failed load does not.
func openFromDisk(data []byte, sha256Hex string) (*library, error) {
	return openFromDirs(candidateDirs(fmt.Sprintf("snowflake-gosnowflake-core-%d", os.Getuid())), data, sha256Hex)
}

func openFromDirs(dirs []string, data []byte, sha256Hex string) (*library, error) {
	var errs []error
	for _, dir := range dirs {
		if err := ensurePrivateDir(dir); err != nil {
			errs = append(errs, err)
			continue
		}
		path, err := writeLibrary(dir, data)
		if err != nil {
			errs = append(errs, err)
			continue
		}
		defer os.Remove(path)
		if err := checkFileSHA256(path, sha256Hex); err != nil {
			return nil, err
		}
		return bind(path, "cache directory "+dir)
	}
	return nil, fmt.Errorf("no private directory to load the library from: %w", errors.Join(errs...))
}

// ensurePrivateDir creates dir with mode 0700, or accepts an existing dir only
// when it is a real directory owned by the current user that no other user
// can write to. An existing dir keeps its mode.
func ensurePrivateDir(dir string) error {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return err
	}
	info, err := os.Lstat(dir)
	if err != nil {
		return err
	}
	if !info.IsDir() {
		return fmt.Errorf("%s is not a directory", dir)
	}
	if st, ok := info.Sys().(*syscall.Stat_t); ok && int(st.Uid) != os.Getuid() {
		return fmt.Errorf("%s is owned by uid %d, not %d", dir, st.Uid, os.Getuid())
	}
	if perm := info.Mode().Perm(); perm&0o022 != 0 {
		return fmt.Errorf("%s is writable by other users (mode %o)", dir, perm)
	}
	return nil
}

// writeLibrary creates a new file in dir and writes data to it. It removes the
// file again when writing fails.
func writeLibrary(dir string, data []byte) (string, error) {
	f, err := os.CreateTemp(dir, "libsf_core-*"+libraryExt)
	if err != nil {
		return "", err
	}
	path := f.Name()
	_, err = f.Write(data)
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		os.Remove(path)
		return "", err
	}
	return path, nil
}

func bind(path, location string) (*library, error) {
	handle, err := dlopen(path)
	if err != nil {
		return nil, fmt.Errorf("load %s: %w", location, err)
	}
	return bindSymbols(handle, location)
}

func dlopen(path string) (uintptr, error) {
	return purego.Dlopen(path, purego.RTLD_NOW|purego.RTLD_LOCAL)
}

func bindSymbols(handle uintptr, location string) (*library, error) {
	lib := &library{location: location}
	for _, s := range lib.symbols() {
		sym, err := purego.Dlsym(handle, s.name)
		if err != nil {
			return nil, fmt.Errorf("load %s: %s: %w", location, s.name, err)
		}
		purego.RegisterFunc(s.fptr, sym)
	}
	return lib, nil
}
