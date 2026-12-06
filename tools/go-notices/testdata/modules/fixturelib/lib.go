// Package fixturelib is a module the tests of go-notices link into a binary.
package fixturelib

// Greeting gives the binary something to call.
func Greeting() string {
	return "hello from fixturelib"
}
