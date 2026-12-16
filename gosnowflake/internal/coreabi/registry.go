// Package coreabi connects the driver to the sf_core library supplied by a
// core module (go.snowflake.com/drivers/gosnowflake/core/...). A core module
// registers itself from init; the driver looks it up with Current.
package coreabi

import (
	"fmt"
	"runtime"
	"sync"
)

const corePathPrefix = "go.snowflake.com/drivers/gosnowflake/core/"

type Core interface {
	// Name is the platform the core was built for, for example "linux-amd64".
	Name() string
	// Mode is "dynamic" or "static".
	Mode() string
	// LoadedFrom describes where the library was loaded from. It is empty
	// until the first successful Version call loads the library.
	LoadedFrom() string
	Version() (string, error)
}

var (
	registryMu        sync.Mutex
	registeredStatic  Core
	registeredDynamic Core
)

// Register records a core. A binary can link both the static and the dynamic
// core for its platform, for example when the application imports the static
// core and a dependency imports core/all; Current then picks the static one.
// Two cores of the same mode have no rule for picking one, so Register panics.
func Register(c Core) {
	registryMu.Lock()
	defer registryMu.Unlock()
	slot := &registeredDynamic
	if c.Mode() == "static" {
		slot = &registeredStatic
	}
	if prev := *slot; prev != nil {
		panic(fmt.Sprintf("gosnowflake: two %s Snowflake cores are linked into this binary: %s and %s",
			c.Mode(), prev.Name(), c.Name()))
	}
	*slot = c
}

// Current returns the static core when one is linked, because linking it
// takes cgo and an explicit import, and the dynamic core otherwise. The
// dynamic library of an unused dynamic core is never loaded.
func Current() (Core, error) {
	registryMu.Lock()
	defer registryMu.Unlock()
	switch {
	case registeredStatic != nil:
		return registeredStatic, nil
	case registeredDynamic != nil:
		return registeredDynamic, nil
	}
	return nil, fmt.Errorf("gosnowflake: no Snowflake core for %s/%s: import %s%s-%s, or %sall",
		runtime.GOOS, runtime.GOARCH, corePathPrefix, runtime.GOOS, runtime.GOARCH, corePathPrefix)
}
