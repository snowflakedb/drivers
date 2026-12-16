// Package liball is a third-party library that uses the driver and imports
// core/all so that it works on every platform.
package liball

import (
	"go.snowflake.com/drivers/gosnowflake"
	_ "go.snowflake.com/drivers/gosnowflake/core/all"
)

func CoreInfo() (string, error) { return gosnowflake.CoreInfo() }
