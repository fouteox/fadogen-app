package main

import (
	"strings"
	"testing"
)

func TestTheEmbeddedConfigurationIsValid(t *testing.T) {
	cfg, err := loadEmbeddedConfig()
	if err != nil {
		t.Fatal(err)
	}
	names := map[string]bool{}
	for _, component := range cfg.Components {
		names[component.Name] = true
	}
	for _, name := range []string{"caddy", "mailpit", "cloudflared"} {
		if !names[name] {
			t.Errorf("the configuration does not describe %s", name)
		}
	}
}

func TestAnUnknownKeyIsRefused(t *testing.T) {
	_, err := parseConfig([]byte(`{"accepted": ["MIT"], "acceptd": ["GPL-3.0"], "components": []}`))
	if err == nil || !strings.Contains(err.Error(), "acceptd") {
		t.Fatalf("want the misspelled key refused, got %v", err)
	}
}

func TestAnExceptionIsValidated(t *testing.T) {
	const sum = "0000000000000000000000000000000000000000000000000000000000000000"
	component := `{"name": "c", "title": "C", "binary": "c", "pin": "c", "version": {"ldflag": "main.Version"}}`
	cases := map[string]string{
		"an unaccepted license": `{"ecosystem": "go", "package": "m", "path": "LICENSE", "sha256": "` + sum + `", "licenses": ["GPL-3.0"], "reason": "r"}`,
		"two answers":           `{"ecosystem": "go", "package": "m", "path": "LICENSE", "sha256": "` + sum + `", "licenses": ["MIT"], "omit": true, "reason": "r"}`,
		"no answer":             `{"ecosystem": "go", "package": "m", "path": "LICENSE", "sha256": "` + sum + `", "reason": "r"}`,
		"no reason":             `{"ecosystem": "go", "package": "m", "path": "LICENSE", "sha256": "` + sum + `", "omit": true, "reason": " "}`,
		"a short sha256":        `{"ecosystem": "go", "package": "m", "path": "LICENSE", "sha256": "abc", "omit": true, "reason": "r"}`,
		"an escaping path":      `{"ecosystem": "npm", "package": "m", "path": "../LICENSE", "sha256": "` + sum + `", "omit": true, "reason": "r"}`,
		"another ecosystem":     `{"ecosystem": "pypi", "package": "m", "path": "LICENSE", "sha256": "` + sum + `", "omit": true, "reason": "r"}`,
	}
	for name, exception := range cases {
		t.Run(name, func(t *testing.T) {
			config := `{"accepted": ["MIT"], "components": [` + component + `], "exceptions": [` + exception + `]}`
			if _, err := parseConfig([]byte(config)); err == nil {
				t.Fatal("accepted")
			}
		})
	}
}

func TestACgoDeclarationNeedsItsToolchainAndAPinnedText(t *testing.T) {
	for name, cgo := range map[string]string{
		"texts without a toolchain": `{"goos": "windows", "reason": "r", "texts": [{"title": "T", "url": "https://raw.githubusercontent.com/o/r/v1/COPYING", "sha256": "0000000000000000000000000000000000000000000000000000000000000000"}]}`,
		"a text from another host":  `{"goos": "windows", "reason": "r", "toolchainMarker": "M", "texts": [{"title": "T", "url": "https://example.com/COPYING", "sha256": "0000000000000000000000000000000000000000000000000000000000000000"}]}`,
		"no reason":                 `{"goos": "darwin", "reason": "", "texts": []}`,
	} {
		t.Run(name, func(t *testing.T) {
			config := `{"accepted": ["MIT"], "components": [{"name": "c", "title": "C", "binary": "c", "pin": "c", "version": {"ldflag": "main.Version"}, "cgo": [` + cgo + `]}]}`
			if _, err := parseConfig([]byte(config)); err == nil {
				t.Fatal("accepted")
			}
		})
	}
}

func TestAComponentTakesItsVersionFromOneSource(t *testing.T) {
	config := `{"accepted": ["MIT"], "components": [{"name": "c", "title": "C", "binary": "c", "pin": "c", "version": {"ldflag": "main.Version", "dependency": "example.com/m"}}]}`
	if _, err := parseConfig([]byte(config)); err == nil {
		t.Fatal("accepted two version sources")
	}
}
