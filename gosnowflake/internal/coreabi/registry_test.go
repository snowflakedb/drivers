package coreabi

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"runtime"
	"strings"
	"testing"
)

type fakeCore struct{ name, mode string }

func (c fakeCore) Name() string             { return c.name }
func (c fakeCore) Mode() string             { return c.mode }
func (c fakeCore) LoadedFrom() string       { return "" }
func (c fakeCore) Version() (string, error) { return "0.0.0", nil }

func resetRegistry(t *testing.T) {
	t.Helper()
	reset := func() {
		registryMu.Lock()
		registeredStatic, registeredDynamic = nil, nil
		registryMu.Unlock()
	}
	reset()
	t.Cleanup(reset)
}

func TestCurrentWithoutCoreNamesTheModules(t *testing.T) {
	resetRegistry(t)

	_, err := Current()

	if err == nil {
		t.Fatal("Current() succeeded with no core registered")
	}
	want := "import go.snowflake.com/drivers/gosnowflake/core/" + runtime.GOOS + "-" + runtime.GOARCH + ", or go.snowflake.com/drivers/gosnowflake/core/all"
	if !strings.Contains(err.Error(), want) {
		t.Fatalf("Current() error = %q, want it to contain %q", err, want)
	}
}

func TestCurrentPrefersStaticCoreInEitherRegistrationOrder(t *testing.T) {
	static := fakeCore{"linux-amd64", "static"}
	dynamic := fakeCore{"linux-amd64", "dynamic"}
	for name, order := range map[string][]Core{
		"static first":  {static, dynamic},
		"dynamic first": {dynamic, static},
	} {
		t.Run(name, func(t *testing.T) {
			resetRegistry(t)
			for _, c := range order {
				Register(c)
			}

			got, err := Current()

			if err != nil || got != static {
				t.Fatalf("Current() = %v, %v; want the static core", got, err)
			}
		})
	}
}

func TestCurrentReturnsDynamicCoreAlone(t *testing.T) {
	resetRegistry(t)
	dynamic := fakeCore{"linux-amd64", "dynamic"}
	Register(dynamic)

	got, err := Current()

	if err != nil || got != dynamic {
		t.Fatalf("Current() = %v, %v; want the dynamic core", got, err)
	}
}

func TestRegisterSecondCoreOfSameModePanicsNamingBoth(t *testing.T) {
	resetRegistry(t)
	Register(fakeCore{"linux-amd64", "dynamic"})

	defer func() {
		msg, _ := recover().(string)
		want := "two dynamic Snowflake cores are linked into this binary: linux-amd64 and linux-arm64"
		if !strings.Contains(msg, want) {
			t.Fatalf("panic = %q, want it to contain %q", msg, want)
		}
	}()
	Register(fakeCore{"linux-arm64", "dynamic"})
}

func TestEmbeddedCoreRejectsHashMismatch(t *testing.T) {
	data := []byte("not a library")
	core := newEmbeddedCore("test-arch", gzipBytes(t, data), strings.Repeat("0", 64))

	_, err := core.Version()

	if err == nil || !strings.Contains(err.Error(), "library sha256 is "+sha256Hex(data)) {
		t.Fatalf("Version() error = %v, want a sha256 mismatch", err)
	}
	if got := core.LoadedFrom(); got != "" {
		t.Fatalf("LoadedFrom() = %q after a failed load, want empty", got)
	}
}

func TestLoadModeIsAutoWhenUnset(t *testing.T) {
	for env, want := range map[string]string{"": "auto", "auto": "auto", "disk": "disk"} {
		t.Setenv(loadModeEnv, env)

		if got := loadMode(); got != want {
			t.Errorf("loadMode() with %s=%q = %q, want %q", loadModeEnv, env, got, want)
		}
	}
}

func TestEmbeddedCoreRejectsUnknownLoadMode(t *testing.T) {
	if runtime.GOOS != "linux" && runtime.GOOS != "darwin" && runtime.GOOS != "windows" {
		t.Skipf("embedded libraries are not loaded on %s", runtime.GOOS)
	}
	t.Setenv(loadModeEnv, "mmap")
	data := []byte("not a library")
	core := newEmbeddedCore("test-arch", gzipBytes(t, data), sha256Hex(data))

	_, err := core.Version()

	want := `SNOWFLAKE_CORE_LOAD_MODE="mmap": want auto`
	if err == nil || !strings.Contains(err.Error(), want) {
		t.Fatalf("Version() error = %v, want it to contain %q", err, want)
	}
}

func gzipBytes(t *testing.T, data []byte) []byte {
	t.Helper()
	var buf bytes.Buffer
	w := gzip.NewWriter(&buf)
	if _, err := w.Write(data); err != nil {
		t.Fatal(err)
	}
	if err := w.Close(); err != nil {
		t.Fatal(err)
	}
	return buf.Bytes()
}

func sha256Hex(data []byte) string {
	sum := sha256.Sum256(data)
	return hex.EncodeToString(sum[:])
}
