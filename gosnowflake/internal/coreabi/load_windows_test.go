package coreabi

import (
	"bytes"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"golang.org/x/sys/windows"
)

func TestPlaceLibraryWritesHashNamedFile(t *testing.T) {
	dir := t.TempDir()
	data := []byte("not a library")

	path, err := placeLibrary(dir, data, sha256Hex(data))
	if err != nil {
		t.Fatal(err)
	}

	if want := filepath.Join(dir, "libsf_core-"+sha256Hex(data)+".dll"); path != want {
		t.Fatalf("placeLibrary() = %s, want %s", path, want)
	}
	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, data) {
		t.Fatalf("file content = %q, want %q", got, data)
	}
	assertEntries(t, dir, 1)
}

func TestPlaceLibraryReusesMatchingFile(t *testing.T) {
	dir := t.TempDir()
	data := []byte("not a library")
	path, err := placeLibrary(dir, data, sha256Hex(data))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.Chmod(path, 0o444); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chmod(path, 0o644) })

	again, err := placeLibrary(dir, data, sha256Hex(data))

	if err != nil || again != path {
		t.Fatalf("placeLibrary() = %s, %v; want %s reused", again, err, path)
	}
	assertEntries(t, dir, 1)
}

func TestPlaceLibraryReplacesMismatchedFile(t *testing.T) {
	dir := t.TempDir()
	data := []byte("not a library")
	path := filepath.Join(dir, "libsf_core-"+sha256Hex(data)+".dll")
	if err := os.WriteFile(path, []byte("tampered"), 0o644); err != nil {
		t.Fatal(err)
	}

	if _, err := placeLibrary(dir, data, sha256Hex(data)); err != nil {
		t.Fatal(err)
	}

	got, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	if !bytes.Equal(got, data) {
		t.Fatalf("file content = %q, want %q", got, data)
	}
	assertEntries(t, dir, 1)
}

func TestInstallLibraryUsesFileHeldOpenByAnotherProcess(t *testing.T) {
	dir := t.TempDir()
	data := []byte("not a library")
	path := filepath.Join(dir, "libsf_core-"+sha256Hex(data)+".dll")
	if err := os.WriteFile(path, data, 0o644); err != nil {
		t.Fatal(err)
	}
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		t.Fatal(err)
	}
	h, err := windows.CreateFile(name, windows.GENERIC_READ, windows.FILE_SHARE_READ, nil,
		windows.OPEN_EXISTING, windows.FILE_ATTRIBUTE_NORMAL, 0)
	if err != nil {
		t.Fatal(err)
	}
	defer windows.CloseHandle(h)
	tmp := filepath.Join(dir, "libsf_core-1.tmp")
	if err := os.WriteFile(tmp, data, 0o644); err != nil {
		t.Fatal(err)
	}

	if err := installLibrary(tmp, path, sha256Hex(data)); err != nil {
		t.Fatalf("installLibrary() = %v, want the file already in place used", err)
	}

	assertEntries(t, dir, 1)
}

func TestOpenFromDirsSkipsUnusableDir(t *testing.T) {
	notADir := filepath.Join(t.TempDir(), "file")
	if err := os.WriteFile(notADir, nil, 0o644); err != nil {
		t.Fatal(err)
	}
	usable := t.TempDir()
	data := []byte("not a library")

	_, err := openFromDirs([]string{notADir, usable}, data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), "load cache directory "+usable) {
		t.Fatalf("openFromDirs() error = %v, want a load failure from %s", err, usable)
	}
}

func assertEntries(t *testing.T, dir string, want int) {
	t.Helper()
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != want {
		t.Fatalf("%s has %d entries, want %d", dir, len(entries), want)
	}
}
