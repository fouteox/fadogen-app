// Command fixtureapp is the binary the tests of go-notices describe.
package main

import (
	"fmt"

	"example.com/fixturelib"
)

// Version is set with -ldflags -X, the way the bundled programs record their
// release.
var Version = "unset"

func main() {
	fmt.Println(fixturelib.Greeting(), Version)
}
