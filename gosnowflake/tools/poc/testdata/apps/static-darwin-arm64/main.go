package main

import (
	"fmt"
	"os"

	"go.snowflake.com/drivers/gosnowflake"
	_ "go.snowflake.com/drivers/gosnowflake/core/darwin-arm64-static"
)

func main() {
	info, err := gosnowflake.CoreInfo()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Println(info)
}
