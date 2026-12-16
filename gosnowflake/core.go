package gosnowflake

import (
	"fmt"

	"go.snowflake.com/drivers/gosnowflake/internal/coreabi"
)

// CoreInfo reports the sf_core version, how the core is linked, and where it
// was loaded from. It returns an error when no core module is imported or the
// core fails to load.
func CoreInfo() (string, error) {
	core, err := coreabi.Current()
	if err != nil {
		return "", err
	}
	version, err := core.Version()
	if err != nil {
		return "", err
	}
	return fmt.Sprintf("sf_core %s (%s, %s) loaded from %s", version, core.Name(), core.Mode(), core.LoadedFrom()), nil
}
