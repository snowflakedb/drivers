//go:build linux || darwin || windows

package coreabi

import (
	"crypto/sha256"
	"encoding/hex"
	"fmt"
	"io"
	"os"
	"path/filepath"
)

// candidateDirs lists the directories the library may be written to, in the
// order they are tried. tempName is the directory created under os.TempDir().
func candidateDirs(tempName string) []string {
	if dir := os.Getenv(coreDirEnv); dir != "" {
		return []string{dir}
	}
	var dirs []string
	if base, err := os.UserCacheDir(); err == nil {
		dirs = append(dirs, filepath.Join(base, "snowflake", "gosnowflake-core"))
	}
	return append(dirs, filepath.Join(os.TempDir(), tempName))
}

func fileSHA256(path string) (string, error) {
	f, err := os.Open(path)
	if err != nil {
		return "", err
	}
	defer f.Close()
	return readerSHA256(f)
}

func readerSHA256(r io.Reader) (string, error) {
	h := sha256.New()
	if _, err := io.Copy(h, r); err != nil {
		return "", err
	}
	return hex.EncodeToString(h.Sum(nil)), nil
}

func checkFileSHA256(path, want string) error {
	got, err := fileSHA256(path)
	if err != nil {
		return err
	}
	if got != want {
		return fmt.Errorf("%s: sha256 is %s, want %s", path, got, want)
	}
	return nil
}
