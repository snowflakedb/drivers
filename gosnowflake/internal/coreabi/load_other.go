//go:build !linux && !darwin && !windows

package coreabi

import (
	"fmt"
	"runtime"
)

func openLibrary(data []byte, sha256Hex, mode string) (*library, error) {
	return nil, fmt.Errorf("loading an embedded library is not supported on %s in this proof of concept", runtime.GOOS)
}
