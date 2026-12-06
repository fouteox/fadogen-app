package main

import (
	"runtime/debug"
	"strings"
	"testing"
)

func TestLdflagValueReadsTheFormsTheGoCommandRecords(t *testing.T) {
	cases := []struct {
		flags, name, want string
	}{
		// Mailpit and cloudflared, as their release binaries record them.
		{`-w -X "github.com/axllent/mailpit/config.Version=v1.31.1"`, "github.com/axllent/mailpit/config.Version", "v1.31.1"},
		{`-X "main.Version=2026.9.1" -X "main.BuildTime=2026-09-11-13:35 UTC" `, "main.Version", "2026.9.1"},
		{`-X 'main.Version=1.2.3'`, "main.Version", "1.2.3"},
		{`-X=main.Version=1.2.3`, "main.Version", "1.2.3"},
		{`-X main.Version=1.2.3 -X main.Other=x`, "main.Other", "x"},
	}
	for _, c := range cases {
		got, ok := ldflagValue(c.flags, c.name)
		if !ok || got != c.want {
			t.Errorf("ldflagValue(%q, %q) = %q, %v; want %q", c.flags, c.name, got, ok, c.want)
		}
	}
	if _, ok := ldflagValue(`-X main.VersionSuffix=x`, "main.Version"); ok {
		t.Error("a longer name matched")
	}
	if _, ok := ldflagValue(`-s -w`, "main.Version"); ok {
		t.Error("found a value where none is set")
	}
}

func TestSameReleaseIgnoresTheLeadingV(t *testing.T) {
	if !sameRelease("v2.11.8", "2.11.8") || !sameRelease("v1.31.1", "v1.31.1") {
		t.Error("equal releases differ")
	}
	if sameRelease("v2.11.8", "2.11.9") {
		t.Error("different releases match")
	}
}

func buildInfo(deps ...*debug.Module) *debug.BuildInfo {
	return &debug.BuildInfo{
		GoVersion: "go1.27.3",
		Main:      debug.Module{Path: "example.com/app", Version: "(devel)"},
		Deps:      deps,
		Settings: []debug.BuildSetting{
			{Key: "GOOS", Value: "linux"},
			{Key: "GOARCH", Value: "arm64"},
			{Key: "CGO_ENABLED", Value: "0"},
		},
	}
}

func TestNewBinaryReadsReplacementsAndSums(t *testing.T) {
	info := buildInfo(
		&debug.Module{Path: "example.com/a", Version: "v1.0.0", Sum: "h1:a="},
		&debug.Module{Path: "example.com/b", Version: "v1.0.0", Replace: &debug.Module{Path: "example.com/fork", Version: "v1.0.1", Sum: "h1:f="}},
	)
	binary, err := newBinary("app", info)
	if err != nil {
		t.Fatal(err)
	}
	if len(binary.Modules) != 2 {
		t.Fatalf("got %d modules", len(binary.Modules))
	}
	replaced := binary.Modules[1]
	if replaced.Linked() != (ModuleVersion{"example.com/fork", "v1.0.1"}) || replaced.Sum != "h1:f=" {
		t.Errorf("the replacement is not what is linked: %+v", replaced)
	}
	if replaced.Required != (ModuleVersion{"example.com/b", "v1.0.0"}) {
		t.Errorf("the required module is lost: %+v", replaced.Required)
	}
}

func TestNewBinaryRefusesWhatCannotBeVerified(t *testing.T) {
	cases := map[string]*debug.BuildInfo{
		"a directory replacement": buildInfo(&debug.Module{Path: "example.com/a", Version: "v1.0.0", Replace: &debug.Module{Path: "../a"}}),
		"a module without sum":    buildInfo(&debug.Module{Path: "example.com/a", Version: "v1.0.0"}),
		"another hash":            buildInfo(&debug.Module{Path: "example.com/a", Version: "v1.0.0", Sum: "h2:x="}),
	}
	development := buildInfo()
	development.GoVersion = "devel go1.28-abcdef"
	cases["a development toolchain"] = development
	experiment := buildInfo()
	experiment.GoVersion = "go1.27.3 X:boringcrypto"
	cases["an experiment suffix"] = experiment
	noTarget := buildInfo()
	noTarget.Settings = nil
	cases["no target"] = noTarget

	for name, info := range cases {
		t.Run(name, func(t *testing.T) {
			if _, err := newBinary("app", info); err == nil {
				t.Fatal("accepted")
			}
		})
	}
}

func TestComponentVersionFollowsItsSource(t *testing.T) {
	info := buildInfo(&debug.Module{Path: "github.com/caddyserver/caddy/v2", Version: "v2.11.8", Sum: "h1:c="})
	info.Settings = append(info.Settings, debug.BuildSetting{Key: "-ldflags", Value: `-X "main.Version=2026.9.1"`})
	binary, err := newBinary("app", info)
	if err != nil {
		t.Fatal(err)
	}
	if v, err := binary.componentVersion(VersionSource{Dependency: "github.com/caddyserver/caddy/v2"}); err != nil || v != "v2.11.8" {
		t.Errorf("dependency: %q, %v", v, err)
	}
	if v, err := binary.componentVersion(VersionSource{Ldflag: "main.Version"}); err != nil || v != "2026.9.1" {
		t.Errorf("ldflag: %q, %v", v, err)
	}
	if _, err := binary.componentVersion(VersionSource{Dependency: "example.com/absent"}); err == nil || !strings.Contains(err.Error(), "links no") {
		t.Errorf("an absent dependency gave %v", err)
	}
}
