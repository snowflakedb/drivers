package coreabi

import (
	"os"
	"path/filepath"
	"testing"
)

func TestDlopenMemfdKeepsDistinctLibrariesApart(t *testing.T) {
	libs := systemLibraries(t, 2)

	first, err := dlopenMemfd(libs[0])
	if err != nil {
		t.Fatal(err)
	}
	second, err := dlopenMemfd(libs[1])
	if err != nil {
		t.Fatal(err)
	}

	if first == second {
		t.Fatalf("two different libraries loaded from memfds share handle %#x", first)
	}
}

// systemLibraries returns the contents of n distinct glibc libraries that are
// safe to load a second copy of. libc itself is not among them.
func systemLibraries(t *testing.T, n int) [][]byte {
	t.Helper()
	var libs [][]byte
	for _, name := range []string{"libm.so.6", "libresolv.so.2", "libdl.so.2", "libutil.so.1", "librt.so.1"} {
		for _, pattern := range []string{"/lib/*-linux-gnu/", "/usr/lib/*-linux-gnu/", "/lib64/", "/usr/lib64/"} {
			matches, _ := filepath.Glob(pattern + name)
			if len(matches) == 0 {
				continue
			}
			data, err := os.ReadFile(matches[0])
			if err != nil {
				t.Fatal(err)
			}
			libs = append(libs, data)
			break
		}
		if len(libs) == n {
			return libs
		}
	}
	t.Skipf("found %d of %d glibc libraries to load", len(libs), n)
	return nil
}
