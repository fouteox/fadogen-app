package main

import (
	"debug/buildinfo"
	"errors"
	"fmt"
	"regexp"
	"runtime/debug"
	"strings"

	"golang.org/x/mod/modfile"
	modmodule "golang.org/x/mod/module"
)

// ModuleVersion names one version of a Go module.
type ModuleVersion struct {
	Path    string
	Version string
}

func (m ModuleVersion) String() string {
	return m.Path + "@" + m.Version
}

// LinkedModule is a module the Go linker recorded in a binary. Required is
// the module as go.mod requires it; Replacement, when set, is the module
// whose code was linked instead. Sum is the h1: sum of the linked code.
type LinkedModule struct {
	Required    ModuleVersion
	Replacement *ModuleVersion
	Sum         string
}

// Linked is the module whose code the binary contains.
func (m LinkedModule) Linked() ModuleVersion {
	if m.Replacement != nil {
		return *m.Replacement
	}
	return m.Required
}

// Binary is the build information of a Go program.
type Binary struct {
	File      string
	GoVersion string
	Main      ModuleVersion
	GOOS      string
	GOARCH    string
	Revision  string
	Cgo       bool
	Settings  map[string]string
	Modules   []LinkedModule
}

// goReleasePattern matches the tags of Go releases, such as go1.27.3. A
// development toolchain or a version carrying an experiment suffix does not
// name a tag whose LICENSE could be fetched.
var goReleasePattern = regexp.MustCompile(`^go1\.[0-9]+(\.[0-9]+)?$`)

// readBinary reads the build information of a Go binary. Every dependency
// must carry the h1: sum of the code linked for it, and a replacement must
// name a module version: a directory replacement leaves nothing that could
// be downloaded and verified.
func readBinary(path string) (*Binary, error) {
	info, err := buildinfo.ReadFile(path)
	if err != nil {
		return nil, fmt.Errorf("%s: reading the Go build information: %w", path, err)
	}
	return newBinary(path, info)
}

func newBinary(path string, info *debug.BuildInfo) (*Binary, error) {
	binary := &Binary{
		File:      path,
		GoVersion: info.GoVersion,
		Main:      ModuleVersion{Path: info.Main.Path, Version: info.Main.Version},
		Settings:  map[string]string{},
	}
	for _, setting := range info.Settings {
		binary.Settings[setting.Key] = setting.Value
	}
	binary.GOOS = binary.Settings["GOOS"]
	binary.GOARCH = binary.Settings["GOARCH"]
	binary.Revision = binary.Settings["vcs.revision"]
	binary.Cgo = binary.Settings["CGO_ENABLED"] == "1"

	var problems []error
	if binary.GOOS == "" || binary.GOARCH == "" {
		problems = append(problems, errors.New("the build information records no GOOS or GOARCH"))
	}
	if cgo := binary.Settings["CGO_ENABLED"]; cgo != "0" && cgo != "1" {
		problems = append(problems, fmt.Errorf("the build information records CGO_ENABLED=%q", cgo))
	}
	if !goReleasePattern.MatchString(binary.GoVersion) {
		problems = append(problems, fmt.Errorf("built with %q, which is not a Go release tag", binary.GoVersion))
	}
	for _, dep := range info.Deps {
		module, err := linkedModule(dep)
		if err != nil {
			problems = append(problems, err)
			continue
		}
		binary.Modules = append(binary.Modules, module)
	}
	if len(problems) > 0 {
		return nil, fmt.Errorf("%s: %w", path, errors.Join(problems...))
	}
	return binary, nil
}

func linkedModule(dep *debug.Module) (LinkedModule, error) {
	module := LinkedModule{Required: ModuleVersion{Path: dep.Path, Version: dep.Version}, Sum: dep.Sum}
	if dep.Replace != nil {
		if modfile.IsDirectoryPath(dep.Replace.Path) || dep.Replace.Version == "" || dep.Replace.Version == "(devel)" {
			return module, fmt.Errorf("%s is replaced by the directory %s, which cannot be downloaded and verified", module.Required, dep.Replace.Path)
		}
		module.Replacement = &ModuleVersion{Path: dep.Replace.Path, Version: dep.Replace.Version}
		module.Sum = dep.Replace.Sum
	}
	linked := module.Linked()
	if err := modmodule.Check(linked.Path, linked.Version); err != nil {
		return module, fmt.Errorf("%s: %w", module.Required, err)
	}
	if !strings.HasPrefix(module.Sum, "h1:") {
		return module, fmt.Errorf("%s records no h1: sum for %s", module.Required, linked)
	}
	return module, nil
}

// componentVersion reads the release of a component from its build
// information, as its configuration declares.
func (b *Binary) componentVersion(source VersionSource) (string, error) {
	if source.Dependency != "" {
		for _, module := range b.Modules {
			if module.Required.Path == source.Dependency {
				return module.Required.Version, nil
			}
		}
		return "", fmt.Errorf("the binary links no %s, which records its version", source.Dependency)
	}
	ldflags := b.Settings["-ldflags"]
	value, ok := ldflagValue(ldflags, source.Ldflag)
	if !ok {
		return "", fmt.Errorf("the -ldflags of the build set no %s: %q", source.Ldflag, ldflags)
	}
	return value, nil
}

// ldflagValue returns the value that `-X name=value` gives to name in the
// linker flags recorded by the Go command, which quotes an argument holding
// spaces or quotes with double or single quotes.
func ldflagValue(flags, name string) (string, bool) {
	args := splitQuoted(flags)
	for i, arg := range args {
		var assignment string
		switch {
		case arg == "-X" || arg == "--X":
			if i+1 >= len(args) {
				return "", false
			}
			assignment = args[i+1]
		case strings.HasPrefix(arg, "-X="):
			assignment = strings.TrimPrefix(arg, "-X=")
		case strings.HasPrefix(arg, "--X="):
			assignment = strings.TrimPrefix(arg, "--X=")
		default:
			continue
		}
		if key, value, found := strings.Cut(assignment, "="); found && key == name {
			return value, true
		}
	}
	return "", false
}

// splitQuoted splits a space-separated list whose elements may be wrapped in
// double or single quotes, the form cmd/go uses when it records flags.
func splitQuoted(s string) []string {
	var args []string
	var current strings.Builder
	inArg := false
	var quote rune
	for _, r := range s {
		switch {
		case quote != 0:
			if r == quote {
				quote = 0
			} else {
				current.WriteRune(r)
			}
		case r == '"' || r == '\'':
			quote = r
			inArg = true
		case r == ' ' || r == '\t' || r == '\n' || r == '\r':
			if inArg {
				args = append(args, current.String())
				current.Reset()
				inArg = false
			}
		default:
			current.WriteRune(r)
			inArg = true
		}
	}
	if inArg {
		args = append(args, current.String())
	}
	return args
}

// sameRelease compares a version read from a binary with a pin of
// bundled-versions.json, which may or may not carry the leading v.
func sameRelease(fromBinary, pin string) bool {
	return strings.TrimPrefix(fromBinary, "v") == strings.TrimPrefix(pin, "v")
}
