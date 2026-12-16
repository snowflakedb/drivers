//go:build linux || darwin

package coreabi

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestOpenFromDiskCreatesPrivateDirAndRemovesFile(t *testing.T) {
	dir := filepath.Join(t.TempDir(), "core")
	t.Setenv(coreDirEnv, dir)
	data := []byte("not a library")

	_, err := openFromDisk(data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), "load cache directory "+dir) {
		t.Fatalf("openFromDisk() error = %v, want a load failure from %s", err, dir)
	}
	assertMode(t, dir, 0o700)
	entries, err := os.ReadDir(dir)
	if err != nil {
		t.Fatal(err)
	}
	if len(entries) != 0 {
		t.Fatalf("directory has %d leftover entries, want none", len(entries))
	}
}

func TestOpenFromDiskAcceptsExistingDirReadableByOthers(t *testing.T) {
	dir := t.TempDir()
	if err := os.Chmod(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	t.Setenv(coreDirEnv, dir)
	data := []byte("not a library")

	_, err := openFromDisk(data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), "load cache directory "+dir) {
		t.Fatalf("openFromDisk() error = %v, want a load failure from %s", err, dir)
	}
	assertMode(t, dir, 0o755)
}

func TestOpenFromDiskRejectsExistingDirWritableByOthers(t *testing.T) {
	dir := t.TempDir()
	if err := os.Chmod(dir, 0o775); err != nil {
		t.Fatal(err)
	}
	t.Setenv(coreDirEnv, dir)
	data := []byte("not a library")

	_, err := openFromDisk(data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), dir+" is writable by other users (mode 775)") {
		t.Fatalf("openFromDisk() error = %v, want a writable-by-others error for %s", err, dir)
	}
	assertMode(t, dir, 0o775)
}

func TestOpenFromDirsSkipsUnwritableDir(t *testing.T) {
	if os.Geteuid() == 0 {
		t.Skip("root can write to a mode 0500 directory")
	}
	readOnly := t.TempDir()
	if err := os.Chmod(readOnly, 0o500); err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { os.Chmod(readOnly, 0o700) })
	writable := t.TempDir()
	data := []byte("not a library")

	_, err := openFromDirs([]string{readOnly, writable}, data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), "load cache directory "+writable) {
		t.Fatalf("openFromDirs() error = %v, want a load failure from %s", err, writable)
	}
	for _, dir := range []string{readOnly, writable} {
		entries, err := os.ReadDir(dir)
		if err != nil {
			t.Fatal(err)
		}
		if len(entries) != 0 {
			t.Fatalf("%s has %d leftover entries, want none", dir, len(entries))
		}
	}
}

func TestOpenFromDiskRejectsSymlinkDir(t *testing.T) {
	target := t.TempDir()
	link := filepath.Join(t.TempDir(), "link")
	if err := os.Symlink(target, link); err != nil {
		t.Fatal(err)
	}
	t.Setenv(coreDirEnv, link)
	data := []byte("not a library")

	_, err := openFromDisk(data, sha256Hex(data))

	if err == nil || !strings.Contains(err.Error(), "is not a directory") {
		t.Fatalf("openFromDisk() error = %v, want a not-a-directory error", err)
	}
}

func assertMode(t *testing.T, dir string, want os.FileMode) {
	t.Helper()
	info, err := os.Stat(dir)
	if err != nil {
		t.Fatal(err)
	}
	if perm := info.Mode().Perm(); perm != want {
		t.Fatalf("%s mode = %o, want %o", dir, perm, want)
	}
}
