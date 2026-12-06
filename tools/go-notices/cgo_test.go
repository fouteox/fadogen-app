package main

import (
	"context"
	"path/filepath"
	"strings"
	"testing"
)

func TestACgoBuildMustMatchItsDeclaration(t *testing.T) {
	const runtimeURL = "https://raw.githubusercontent.com/mingw-w64/mingw-w64/v14.0.0/COPYING.MinGW-w64-runtime/COPYING.MinGW-w64-runtime.txt"
	const runtimeText = "MinGW-w64 runtime licensing\n"
	component := Component{Name: "c", Title: "C", Cgo: []CgoBuild{{
		GOOS:            "windows",
		ToolchainMarker: "Built by MinGW-Builds project",
		Texts:           []PinnedText{{Title: "MinGW-w64 runtime", URL: runtimeURL, SHA256: sha(runtimeText)}},
		Reason:          "r",
	}}}
	env := &environment{http: memoryFetcher(map[string]string{runtimeURL: runtimeText})}
	binaryWith := func(goos, content string) *Binary {
		path := filepath.Join(t.TempDir(), "c.exe")
		writeFile(t, path, content)
		return &Binary{File: path, GOOS: goos, Cgo: true}
	}

	texts, err := env.cgoTexts(context.Background(), component, binaryWith("windows", "GCC: (x86_64-posix-seh-rev0, Built by MinGW-Builds project) 16.1.0"))
	if err != nil || len(texts) != 1 || texts[0].Text != runtimeText {
		t.Fatalf("got %v, %v", texts, err)
	}

	for name, c := range map[string]struct {
		binary  *Binary
		problem string
	}{
		"an undeclared GOOS": {binaryWith("darwin", "anything"), "does not declare"},
		"another toolchain":  {binaryWith("windows", "GCC: (Rev2, Built by MSYS2 project) 15.2.0"), "does not name the toolchain"},
	} {
		t.Run(name, func(t *testing.T) {
			_, err := env.cgoTexts(context.Background(), component, c.binary)
			if err == nil || !strings.Contains(err.Error(), c.problem) {
				t.Fatalf("want %q, got %v", c.problem, err)
			}
		})
	}

	changed := &environment{http: memoryFetcher(map[string]string{runtimeURL: "an edited text\n"})}
	_, err = changed.cgoTexts(context.Background(), component, binaryWith("windows", "Built by MinGW-Builds project"))
	if err == nil || !strings.Contains(err.Error(), "no longer has the reviewed sha256") {
		t.Fatalf("want a changed runtime text refused, got %v", err)
	}
}
