package main

import (
	"fmt"
	"os"

	"go.snowflake.com/drivers/gosnowflake"
)

func main() {
	info, err := gosnowflake.CoreInfo()
	if err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
	fmt.Println(info)
}
