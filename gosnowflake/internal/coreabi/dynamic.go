package coreabi

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"os"
	"sync"
	"unsafe"
)

// loadModeEnv selects how an embedded library is loaded: "auto", "memory"
// (Linux only) or "disk". "auto", the default when unset, means memory with a
// disk fallback on Linux, and disk elsewhere.
const loadModeEnv = "SNOWFLAKE_CORE_LOAD_MODE"

// coreDirEnv overrides the private directory the library is written to before
// it is loaded from disk.
const coreDirEnv = "SNOWFLAKE_CORE_DIR"

type library struct {
	location   string
	getVersion func(out **byte) int32
	freeString func(p *byte)
}

type symbol struct {
	name string
	fptr any
}

// symbols lists the C functions bound from the library, in lookup order.
func (lib *library) symbols() []symbol {
	return []symbol{
		{"sf_core_get_version", &lib.getVersion},
		{"sf_core_free_string", &lib.freeString},
	}
}

type embeddedCore struct {
	name string
	load func() (*library, error)
}

// RegisterEmbedded registers a core whose library is embedded gzip-compressed.
// The library is decompressed, checked against sha256Hex, and loaded on first
// use.
func RegisterEmbedded(name string, gz []byte, sha256Hex string) {
	Register(newEmbeddedCore(name, gz, sha256Hex))
}

func newEmbeddedCore(name string, gz []byte, sha256Hex string) *embeddedCore {
	return &embeddedCore{
		name: name,
		load: sync.OnceValues(func() (*library, error) {
			data, err := gunzip(gz)
			if err != nil {
				return nil, fmt.Errorf("gosnowflake: core %s: decompress library: %w", name, err)
			}
			if err := checkSHA256(data, sha256Hex); err != nil {
				return nil, fmt.Errorf("gosnowflake: core %s: %w", name, err)
			}
			lib, err := openLibrary(data, sha256Hex, loadMode())
			if err != nil {
				return nil, fmt.Errorf("gosnowflake: core %s: %w", name, err)
			}
			return lib, nil
		}),
	}
}

func (c *embeddedCore) Name() string { return c.name }

func (c *embeddedCore) Mode() string { return "dynamic" }

func (c *embeddedCore) LoadedFrom() string {
	lib, err := c.load()
	if err != nil {
		return ""
	}
	return lib.location
}

func (c *embeddedCore) Version() (string, error) {
	lib, err := c.load()
	if err != nil {
		return "", err
	}
	var out *byte
	if rc := lib.getVersion(&out); rc != 0 {
		return "", fmt.Errorf("gosnowflake: sf_core_get_version returned %d", rc)
	}
	defer lib.freeString(out)
	return goString(out), nil
}

func loadMode() string {
	if mode := os.Getenv(loadModeEnv); mode != "" {
		return mode
	}
	return "auto"
}

func gunzip(gz []byte) ([]byte, error) {
	r, err := gzip.NewReader(bytes.NewReader(gz))
	if err != nil {
		return nil, err
	}
	defer r.Close()
	return io.ReadAll(r)
}

func checkSHA256(data []byte, want string) error {
	sum := sha256.Sum256(data)
	if got := hex.EncodeToString(sum[:]); got != want {
		return fmt.Errorf("library sha256 is %s, want %s", got, want)
	}
	return nil
}

func goString(p *byte) string {
	if p == nil {
		return ""
	}
	n := 0
	for *(*byte)(unsafe.Add(unsafe.Pointer(p), n)) != 0 {
		n++
	}
	return string(unsafe.Slice(p, n))
}
