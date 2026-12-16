package main

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"maps"
	"os"
	"path"
	"path/filepath"
	"slices"
	"strings"
	"testing"
)

var update = flag.Bool("update", false, "rewrite testdata/golden from the generator output")

// goldenPlatforms are the dynamic platforms a release ships.
var goldenPlatforms = []string{
	"darwin-amd64",
	"darwin-arm64",
	"linux-amd64",
	"linux-arm64",
	"windows-amd64",
	"windows-arm64",
}

// goldenStatic are the static platforms a release ships, with representative
// native link flags. Real flags come from rustc's native-static-libs output.
var goldenStatic = map[string]string{
	"darwin-amd64": "-framework CoreFoundation -framework Security -liconv -lSystem -lc -lm",
	"darwin-arm64": "-framework CoreFoundation -framework Security -liconv -lSystem -lc -lm",
	"linux-amd64":  "-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc",
	"linux-arm64":  "-lgcc_s -lutil -lrt -lpthread -lm -ldl -lc",
}

const goldenDir = "testdata/golden"

func fakeDynamic(platform string) []byte { return []byte("fake sf_core " + platform + "\n") }

func fakeStatic(platform string) []byte { return []byte("fake libsf_core.a " + platform + "\n") }

// TestGolden generates a release from fake libraries and compares the module
// directories with testdata/golden. The golden files are the generated Go
// files and go.mod files, plus a MANIFEST per module; the libraries themselves
// are not kept, so the test checks them against the fake inputs instead. The
// fake library bytes are fixed, so the hashes the Go files embed are stable.
// testdata/driver stands in for the driver source, so the golden go.mod files
// do not change with the driver's dependencies.
func TestGolden(t *testing.T) {
	out := t.TempDir()
	libs := t.TempDir()
	cfg := config{
		version:       "v1.2.3",
		driverSrc:     filepath.Join("testdata", "driver"),
		license:       filepath.Join("..", "..", "..", "LICENSE"),
		dirs:          out,
		dynamic:       platformFlag{},
		static:        platformFlag{},
		staticLDFlags: platformFlag{},
	}
	for _, p := range goldenPlatforms {
		lib := filepath.Join(libs, p)
		if err := os.WriteFile(lib, fakeDynamic(p), 0o644); err != nil {
			t.Fatal(err)
		}
		cfg.dynamic[p] = lib
	}
	for p, ldflags := range goldenStatic {
		lib := filepath.Join(libs, p+".a")
		if err := os.WriteFile(lib, fakeStatic(p), 0o644); err != nil {
			t.Fatal(err)
		}
		cfg.static[p] = lib
		cfg.staticLDFlags[p] = ldflags
	}
	if err := run(cfg); err != nil {
		t.Fatal(err)
	}

	generated, err := readTree(filepath.Join(out, "core"), "core")
	if err != nil {
		t.Fatal(err)
	}
	for _, p := range goldenPlatforms {
		checkEmbeddedLibrary(t, generated, p, fakeDynamic(p))
	}
	for p := range goldenStatic {
		rel := "core/" + p + "-static/libsf_core.a"
		if !bytes.Equal(generated[rel], fakeStatic(p)) {
			t.Errorf("%s = %q, want %q", rel, generated[rel], fakeStatic(p))
		}
	}
	got := goldenFiles(generated)
	driverMod, err := os.ReadFile(filepath.Join(out, "gosnowflake", "go.mod"))
	if err != nil {
		t.Fatal(err)
	}
	got["gosnowflake/go.mod"] = driverMod
	license, err := os.ReadFile(cfg.license)
	if err != nil {
		t.Fatal(err)
	}
	if driverLicense, err := os.ReadFile(filepath.Join(out, "gosnowflake", "LICENSE")); err != nil || !bytes.Equal(driverLicense, license) {
		t.Errorf("driver release LICENSE does not match %s: %v", cfg.license, err)
	}

	if *update {
		if err := writeTree(goldenDir, got); err != nil {
			t.Fatal(err)
		}
		return
	}
	want, err := readTree(goldenDir, "")
	if err != nil {
		t.Fatal(err)
	}
	maps.DeleteFunc(want, func(rel string, _ []byte) bool { return !isGoldenFile(rel) })
	if diffs := diffTrees(want, got); len(diffs) > 0 {
		for _, d := range diffs {
			t.Error(d)
		}
		t.Log("regenerate with: gosnowflake/tools/coregen/update-golden.sh")
	}
}

// checkEmbeddedLibrary checks that the dynamic module for platform embeds lib
// gzip-compressed and registers it under the SHA-256 of lib, which coreabi
// verifies after decompressing.
func checkEmbeddedLibrary(t *testing.T, generated map[string][]byte, platform string, lib []byte) {
	t.Helper()
	dir := "core/" + platform + "/"
	var gzNames []string
	for rel := range generated {
		if strings.HasPrefix(rel, dir) && strings.HasSuffix(rel, ".gz") {
			gzNames = append(gzNames, rel)
		}
	}
	if len(gzNames) != 1 {
		t.Errorf("%s has compressed libraries %v, want one", dir, gzNames)
		return
	}
	r, err := gzip.NewReader(bytes.NewReader(generated[gzNames[0]]))
	if err != nil {
		t.Errorf("%s: %v", gzNames[0], err)
		return
	}
	data, err := io.ReadAll(r)
	if err != nil {
		t.Errorf("%s: %v", gzNames[0], err)
		return
	}
	if !bytes.Equal(data, lib) {
		t.Errorf("%s decompresses to %q, want %q", gzNames[0], data, lib)
	}
	goos, goarch, _ := strings.Cut(platform, "-")
	src := dir + "core_" + goos + "_" + goarch + ".go"
	sum := sha256.Sum256(lib)
	if want := fmt.Sprintf("library, %q)", hex.EncodeToString(sum[:])); !bytes.Contains(generated[src], []byte(want)) {
		t.Errorf("%s does not register the library with %s", src, want)
	}
}

const manifestName = "MANIFEST"

// isGoldenFile reports whether a file is kept in testdata/golden. Libraries
// and LICENSE copies are not; each module's MANIFEST lists them instead.
func isGoldenFile(rel string) bool {
	base := path.Base(rel)
	return base == "go.mod" || base == manifestName || strings.HasSuffix(base, ".go")
}

// goldenFiles selects the golden files from a generated core/ tree and adds a
// MANIFEST to each module listing every file the module contains.
func goldenFiles(generated map[string][]byte) map[string][]byte {
	files := map[string][]byte{}
	manifests := map[string][]string{}
	for rel, data := range generated {
		dir, name := path.Split(rel)
		manifests[dir] = append(manifests[dir], name)
		if isGoldenFile(rel) {
			files[rel] = data
		}
	}
	for dir, names := range manifests {
		slices.Sort(names)
		files[dir+manifestName] = []byte(strings.Join(names, "\n") + "\n")
	}
	return files
}

// readTree returns the regular files under root, keyed by slash-separated
// path relative to root and prefixed with prefix.
func readTree(root, prefix string) (map[string][]byte, error) {
	files := map[string][]byte{}
	err := filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
		if err != nil || d.IsDir() {
			return err
		}
		rel, err := filepath.Rel(root, p)
		if err != nil {
			return err
		}
		data, err := os.ReadFile(p)
		if err != nil {
			return err
		}
		files[filepath.ToSlash(filepath.Join(prefix, rel))] = data
		return nil
	})
	return files, err
}

func writeTree(root string, files map[string][]byte) error {
	if err := os.RemoveAll(root); err != nil {
		return err
	}
	for rel, data := range files {
		p := filepath.Join(root, filepath.FromSlash(rel))
		if err := os.MkdirAll(filepath.Dir(p), 0o755); err != nil {
			return err
		}
		if err := os.WriteFile(p, data, 0o644); err != nil {
			return err
		}
	}
	return nil
}

func diffTrees(want, got map[string][]byte) []string {
	var diffs []string
	for _, rel := range sortedFileKeys(want) {
		g, ok := got[rel]
		switch {
		case !ok:
			diffs = append(diffs, fmt.Sprintf("%s: in %s but no longer generated", rel, goldenDir))
		case !bytes.Equal(want[rel], g):
			diffs = append(diffs, fmt.Sprintf("%s: generated content differs from %s", rel, goldenDir))
		}
	}
	for _, rel := range sortedFileKeys(got) {
		if _, ok := want[rel]; !ok {
			diffs = append(diffs, fmt.Sprintf("%s: generated but missing from %s", rel, goldenDir))
		}
	}
	return diffs
}

func sortedFileKeys(m map[string][]byte) []string {
	keys := make([]string, 0, len(m))
	for k := range m {
		keys = append(keys, k)
	}
	slices.Sort(keys)
	return keys
}
