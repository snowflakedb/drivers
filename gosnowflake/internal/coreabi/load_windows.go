package coreabi

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"

	"github.com/ebitengine/purego"
	"golang.org/x/sys/windows"
)

func openLibrary(data []byte, sha256Hex, mode string) (*library, error) {
	switch mode {
	case "auto", "disk":
		return openFromDirs(candidateDirs("snowflake-gosnowflake-core"), data, sha256Hex)
	default:
		return nil, fmt.Errorf("%s=%q: want auto or disk; memory is not supported on Windows", loadModeEnv, mode)
	}
}

// openFromDirs loads the library from the first directory that holds or
// accepts it. Windows cannot delete a loaded DLL, so the file is named after
// its content hash, kept, and reused by later processes. A directory where the
// file cannot be placed moves on to the next candidate; a hash mismatch or a
// failed load does not.
func openFromDirs(dirs []string, data []byte, sha256Hex string) (*library, error) {
	var errs []error
	for _, dir := range dirs {
		path, err := placeLibrary(dir, data, sha256Hex)
		if err != nil {
			errs = append(errs, err)
			continue
		}
		return verifyAndBind(path, sha256Hex, "cache directory "+dir)
	}
	return nil, fmt.Errorf("no directory to load the library from: %w", errors.Join(errs...))
}

// placeLibrary returns the path of libsf_core-<sha256>.dll in dir. It writes
// the file when it is missing or its content does not match, through a
// temporary file that is renamed into place.
func placeLibrary(dir string, data []byte, sha256Hex string) (string, error) {
	dir, err := filepath.Abs(dir)
	if err != nil {
		return "", err
	}
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return "", err
	}
	path := filepath.Join(dir, "libsf_core-"+sha256Hex+".dll")
	if got, _ := fileSHA256(path); got == sha256Hex {
		return path, nil
	}
	f, err := os.CreateTemp(dir, "libsf_core-*.tmp")
	if err != nil {
		return "", err
	}
	tmp := f.Name()
	_, err = f.Write(data)
	if closeErr := f.Close(); err == nil {
		err = closeErr
	}
	if err != nil {
		os.Remove(tmp)
		return "", err
	}
	return path, installLibrary(tmp, path, sha256Hex)
}

// installLibrary renames tmp to path. A process that placed the same file
// first and holds it open or loaded makes the rename fail; its file is used
// when the content matches.
func installLibrary(tmp, path, sha256Hex string) error {
	err := os.Rename(tmp, path)
	if err == nil {
		return nil
	}
	os.Remove(tmp)
	if got, _ := fileSHA256(path); got == sha256Hex {
		return nil
	}
	return err
}

// verifyAndBind holds the file open without write sharing while it checks the
// hash and loads the library, so the file cannot change in between.
func verifyAndBind(path, sha256Hex, location string) (*library, error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	h, err := windows.CreateFile(name, windows.GENERIC_READ, windows.FILE_SHARE_READ, nil,
		windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		return nil, fmt.Errorf("open %s: %w", path, err)
	}
	f := os.NewFile(uintptr(h), path)
	defer f.Close()
	got, err := readerSHA256(f)
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", path, err)
	}
	if got != sha256Hex {
		return nil, fmt.Errorf("%s: sha256 is %s, want %s", path, got, sha256Hex)
	}
	return bind(path, location)
}

// bind loads the library from path. Its dependencies are resolved from the
// application directory, System32 and directories added with AddDllDirectory,
// never from the cache directory: the hash check covers the library itself,
// not files placed next to it.
func bind(path, location string) (*library, error) {
	handle, err := windows.LoadLibraryEx(path, 0, windows.LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)
	if err != nil {
		return nil, fmt.Errorf("load %s: %w", location, err)
	}
	lib := &library{location: location}
	for _, s := range lib.symbols() {
		sym, err := windows.GetProcAddress(handle, s.name)
		if err != nil {
			return nil, fmt.Errorf("load %s: %s: %w", location, s.name, err)
		}
		purego.RegisterFunc(s.fptr, sym)
	}
	return lib, nil
}
