package main

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"regexp"
	"strings"
)

// config.json is compiled into the command, so a run always applies the
// policy of the checkout it was built from.
//
//go:embed config.json
var embeddedConfig []byte

// Config is the policy of the notices: which components to describe, which
// licenses they may bring, and the files the classifier needs a reviewed
// answer for.
type Config struct {
	Accepted   []string    `json:"accepted"`
	Components []Component `json:"components"`
	Exceptions []Exception `json:"exceptions"`
}

// Component is one Go program bundled into the installers.
type Component struct {
	// Name is the directory of the component under licenses/.
	Name  string `json:"name"`
	Title string `json:"title"`
	// Binary is the file name in src-tauri/resources, without the .exe that
	// the Windows build carries.
	Binary string `json:"binary"`
	// Pin is the key of bundled-versions.json that pins the release.
	Pin     string        `json:"pin"`
	Version VersionSource `json:"version"`
	// Npm declares a JavaScript bundle embedded in the binary.
	Npm *NpmSource `json:"npm,omitempty"`
	// Cgo declares, per GOOS, what a build with cgo enabled links besides Go
	// code. A cgo build on a GOOS without a declaration fails the run.
	Cgo []CgoBuild `json:"cgo,omitempty"`
}

// CgoBuild is the reviewed account of a cgo build on one GOOS. C code that a
// Go module compiles through cgo is part of that module and covered by its
// files; what remains is the C runtime of the toolchain, linked statically,
// and system libraries, loaded at run time and never redistributed.
type CgoBuild struct {
	GOOS string `json:"goos"`
	// ToolchainMarker is text the binary must contain, which names the C
	// toolchain whose runtime Texts describe. Another toolchain fails the
	// run, since its runtime may carry other notices.
	ToolchainMarker string `json:"toolchainMarker,omitempty"`
	// Texts are the notices of that statically linked runtime.
	Texts  []PinnedText `json:"texts"`
	Reason string       `json:"reason"`
}

// PinnedText is a license text fetched from a fixed URL and checked against
// the sha256 of the reviewed content.
type PinnedText struct {
	Title  string `json:"title"`
	URL    string `json:"url"`
	SHA256 string `json:"sha256"`
}

// VersionSource says where the build information records the release of a
// component: the version of a linked module, or a value set with -ldflags -X.
// Exactly one is set.
type VersionSource struct {
	Dependency string `json:"dependency,omitempty"`
	Ldflag     string `json:"ldflag,omitempty"`
}

// NpmSource locates the lockfile of an embedded bundle in the GitHub
// repository the binary is built from, at the vcs.revision of its build
// information.
type NpmSource struct {
	Repository string `json:"repository"`
	Lockfile   string `json:"lockfile"`
}

// Exception is the reviewed answer for one exact file that the classifier
// cannot judge: the licenses it carries, or that it is a notice to keep
// verbatim, or that it describes nothing the binary contains and is left
// out. The sha256 ties the answer to the reviewed content, so a changed file
// needs a new review, while a new release that ships the same file keeps it.
type Exception struct {
	Ecosystem string   `json:"ecosystem"`
	Package   string   `json:"package"`
	Path      string   `json:"path"`
	SHA256    string   `json:"sha256"`
	Licenses  []string `json:"licenses,omitempty"`
	Notice    bool     `json:"notice,omitempty"`
	Omit      bool     `json:"omit,omitempty"`
	Reason    string   `json:"reason"`
}

var (
	componentNamePattern = regexp.MustCompile(`^[a-z0-9][a-z0-9-]*$`)
	repositoryPattern    = regexp.MustCompile(`^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$`)
	sha256Pattern        = regexp.MustCompile(`^[0-9a-f]{64}$`)
)

func loadEmbeddedConfig() (*Config, error) {
	return parseConfig(embeddedConfig)
}

// parseConfig decodes the configuration strictly: an unknown key is an
// error, so a misspelled field never silently drops a check.
func parseConfig(data []byte) (*Config, error) {
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	var cfg Config
	if err := decoder.Decode(&cfg); err != nil {
		return nil, fmt.Errorf("config.json: %w", err)
	}
	if decoder.More() {
		return nil, errors.New("config.json: trailing data after the configuration")
	}
	if err := cfg.validate(); err != nil {
		return nil, fmt.Errorf("config.json: %w", err)
	}
	return &cfg, nil
}

func (c *Config) validate() error {
	var problems []error
	accepted := map[string]bool{}
	if len(c.Accepted) == 0 {
		problems = append(problems, errors.New("the accepted list is empty"))
	}
	for _, license := range c.Accepted {
		if strings.TrimSpace(license) != license || license == "" {
			problems = append(problems, fmt.Errorf("accepted license %q is not a bare identifier", license))
		}
		if accepted[license] {
			problems = append(problems, fmt.Errorf("accepted license %s is listed twice", license))
		}
		accepted[license] = true
	}

	names := map[string]bool{}
	if len(c.Components) == 0 {
		problems = append(problems, errors.New("no component is declared"))
	}
	for _, component := range c.Components {
		if err := component.validate(); err != nil {
			problems = append(problems, err)
		}
		if names[component.Name] {
			problems = append(problems, fmt.Errorf("component %s is declared twice", component.Name))
		}
		names[component.Name] = true
	}

	keys := map[string]bool{}
	for _, exception := range c.Exceptions {
		if err := exception.validate(accepted); err != nil {
			problems = append(problems, err)
		}
		key := exception.key()
		if keys[key] {
			problems = append(problems, fmt.Errorf("exception for %s %s is declared twice", exception.Package, exception.Path))
		}
		keys[key] = true
	}
	return errors.Join(problems...)
}

func (c Component) validate() error {
	var problems []error
	if !componentNamePattern.MatchString(c.Name) {
		problems = append(problems, fmt.Errorf("component name %q is not a directory name", c.Name))
	}
	if c.Title == "" {
		problems = append(problems, fmt.Errorf("component %s has no title", c.Name))
	}
	if !componentNamePattern.MatchString(c.Binary) {
		problems = append(problems, fmt.Errorf("component %s: binary %q is not a file name", c.Name, c.Binary))
	}
	if c.Pin == "" {
		problems = append(problems, fmt.Errorf("component %s names no pin", c.Name))
	}
	if (c.Version.Dependency == "") == (c.Version.Ldflag == "") {
		problems = append(problems, fmt.Errorf("component %s: the version comes from exactly one of dependency and ldflag", c.Name))
	}
	goos := map[string]bool{}
	for _, build := range c.Cgo {
		if err := build.validate(c.Name); err != nil {
			problems = append(problems, err)
		}
		if goos[build.GOOS] {
			problems = append(problems, fmt.Errorf("component %s: cgo on %s is declared twice", c.Name, build.GOOS))
		}
		goos[build.GOOS] = true
	}
	if c.Npm != nil {
		if !repositoryPattern.MatchString(c.Npm.Repository) {
			problems = append(problems, fmt.Errorf("component %s: npm repository %q is not owner/name", c.Name, c.Npm.Repository))
		}
		if !isRelativeSlashPath(c.Npm.Lockfile) {
			problems = append(problems, fmt.Errorf("component %s: npm lockfile %q is not a path inside the repository", c.Name, c.Npm.Lockfile))
		}
	}
	return errors.Join(problems...)
}

func (b CgoBuild) validate(component string) error {
	var problems []error
	label := fmt.Sprintf("component %s: cgo on %q", component, b.GOOS)
	if !componentNamePattern.MatchString(b.GOOS) {
		problems = append(problems, fmt.Errorf("%s: goos is not a GOOS value", label))
	}
	if strings.TrimSpace(b.Reason) == "" {
		problems = append(problems, fmt.Errorf("%s: gives no reason", label))
	}
	if len(b.Texts) > 0 && b.ToolchainMarker == "" {
		problems = append(problems, fmt.Errorf("%s: runtime texts need the toolchain marker they belong to", label))
	}
	for _, text := range b.Texts {
		if text.Title == "" {
			problems = append(problems, fmt.Errorf("%s: a text has no title", label))
		}
		if !strings.HasPrefix(text.URL, "https://"+githubRawHost+"/") {
			problems = append(problems, fmt.Errorf("%s: %s is not on https://%s", label, text.URL, githubRawHost))
		}
		if !sha256Pattern.MatchString(text.SHA256) {
			problems = append(problems, fmt.Errorf("%s: the sha256 of %s is not 64 lowercase hexadecimal digits", label, text.Title))
		}
	}
	return errors.Join(problems...)
}

// cgoFor returns the cgo declaration of a GOOS, or nil.
func (c Component) cgoFor(goos string) *CgoBuild {
	for i := range c.Cgo {
		if c.Cgo[i].GOOS == goos {
			return &c.Cgo[i]
		}
	}
	return nil
}

func (e Exception) validate(accepted map[string]bool) error {
	var problems []error
	label := fmt.Sprintf("exception for %s %s", e.Package, e.Path)
	if e.Ecosystem != ecosystemGo && e.Ecosystem != ecosystemNpm {
		problems = append(problems, fmt.Errorf("%s: ecosystem %q is neither go nor npm", label, e.Ecosystem))
	}
	if e.Package == "" {
		problems = append(problems, fmt.Errorf("%s: names no package", label))
	}
	if !isRelativeSlashPath(e.Path) {
		problems = append(problems, fmt.Errorf("%s: path is not relative to the package root", label))
	}
	if !sha256Pattern.MatchString(e.SHA256) {
		problems = append(problems, fmt.Errorf("%s: sha256 is not 64 lowercase hexadecimal digits", label))
	}
	answers := 0
	if len(e.Licenses) > 0 {
		answers++
	}
	if e.Notice {
		answers++
	}
	if e.Omit {
		answers++
	}
	if answers != 1 {
		problems = append(problems, fmt.Errorf("%s: gives exactly one of licenses, notice and omit", label))
	}
	for _, license := range e.Licenses {
		if !accepted[license] {
			problems = append(problems, fmt.Errorf("%s: %s is not in the accepted list", label, license))
		}
	}
	if strings.TrimSpace(e.Reason) == "" {
		problems = append(problems, fmt.Errorf("%s: gives no reason", label))
	}
	return errors.Join(problems...)
}

func (e Exception) key() string {
	return strings.Join([]string{e.Ecosystem, e.Package, e.Path, e.SHA256}, "\x00")
}

func isRelativeSlashPath(p string) bool {
	if p == "" || strings.HasPrefix(p, "/") || strings.Contains(p, "\\") {
		return false
	}
	for _, segment := range strings.Split(p, "/") {
		if segment == "" || segment == "." || segment == ".." {
			return false
		}
	}
	return true
}

// locateBinary finds the component in the resources directory. The Windows
// build carries an .exe suffix; finding both forms, or neither, is an error,
// since the notice must describe the one binary the installer ships.
func (c Component) locateBinary(resources string) (string, error) {
	var found []string
	for _, name := range []string{c.Binary, c.Binary + ".exe"} {
		candidate := filepath.Join(resources, name)
		info, err := os.Stat(candidate)
		if errors.Is(err, os.ErrNotExist) {
			continue
		}
		if err != nil {
			return "", err
		}
		if !info.Mode().IsRegular() {
			return "", fmt.Errorf("%s is not a regular file", candidate)
		}
		found = append(found, candidate)
	}
	switch len(found) {
	case 0:
		return "", fmt.Errorf("%s: no %s binary in %s, run setup-binaries first", c.Title, c.Binary, resources)
	case 1:
		return found[0], nil
	default:
		return "", fmt.Errorf("%s: both %s and %s.exe are in %s", c.Title, c.Binary, c.Binary, resources)
	}
}

// readPins reads bundled-versions.json, the pins setup-binaries downloads.
func readPins(path string) (map[string]string, error) {
	data, err := os.ReadFile(path)
	if err != nil {
		return nil, err
	}
	pins := map[string]string{}
	if err := json.Unmarshal(data, &pins); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return pins, nil
}
