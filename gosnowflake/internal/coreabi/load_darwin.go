package coreabi

import "fmt"

const libraryExt = ".dylib"

func openLibrary(data []byte, sha256Hex, mode string) (*library, error) {
	switch mode {
	case "auto", "disk":
		return openFromDisk(data, sha256Hex)
	default:
		return nil, fmt.Errorf("%s=%q: want auto or disk; memory is not supported on macOS", loadModeEnv, mode)
	}
}
