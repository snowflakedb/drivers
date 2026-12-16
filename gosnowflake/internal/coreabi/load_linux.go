package coreabi

import (
	"fmt"

	"golang.org/x/sys/unix"
)

const libraryExt = ".so"

func openLibrary(data []byte, sha256Hex, mode string) (*library, error) {
	switch mode {
	case "disk":
		return openFromDisk(data, sha256Hex)
	case "memory":
		return openFromMemory(data)
	case "auto":
		lib, memErr := openFromMemory(data)
		if memErr == nil {
			return lib, nil
		}
		lib, diskErr := openFromDisk(data, sha256Hex)
		if diskErr != nil {
			return nil, fmt.Errorf("memory: %v; disk: %w", memErr, diskErr)
		}
		return lib, nil
	default:
		return nil, fmt.Errorf("%s=%q: want auto, memory or disk", loadModeEnv, mode)
	}
}

func openFromMemory(data []byte) (*library, error) {
	handle, err := dlopenMemfd(data)
	if err != nil {
		return nil, err
	}
	return bindSymbols(handle, "memory")
}

// dlopenMemfd writes data to a memfd and loads it through /proc/self/fd/<n>.
// glibc remembers a loaded library by that path, so the descriptor stays open
// for the life of the process once the library is loaded: a closed descriptor
// number is reused, and loading another memfd through the same path would
// return this library. The descriptor is closed only when loading fails.
func dlopenMemfd(data []byte) (uintptr, error) {
	fd, err := unix.MemfdCreate("libsf_core", unix.MFD_CLOEXEC)
	if err != nil {
		return 0, fmt.Errorf("memfd_create: %w", err)
	}
	if err := writeAll(fd, data); err != nil {
		unix.Close(fd)
		return 0, fmt.Errorf("write memfd: %w", err)
	}
	handle, err := dlopen(fmt.Sprintf("/proc/self/fd/%d", fd))
	if err != nil {
		unix.Close(fd)
		return 0, fmt.Errorf("load memory: %w", err)
	}
	return handle, nil
}

func writeAll(fd int, data []byte) error {
	for len(data) > 0 {
		n, err := unix.Write(fd, data)
		if err != nil {
			if err == unix.EINTR {
				continue
			}
			return err
		}
		data = data[n:]
	}
	return nil
}
