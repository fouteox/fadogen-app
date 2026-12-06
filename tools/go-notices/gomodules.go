package main

import (
	"archive/zip"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"os/exec"
	"strings"

	"golang.org/x/mod/module"
	"golang.org/x/mod/sumdb/dirhash"
)

// goProxy is the only module source a production run uses, and sumDB the
// checksum database the go command checks every new download against.
const (
	goProxy = "https://proxy.golang.org"
	sumDB   = "sum.golang.org"
)

// moduleFetcher downloads module zips and reports where each one is.
type moduleFetcher interface {
	download(ctx context.Context, modules []ModuleVersion) (map[ModuleVersion]string, error)
}

// goModuleFetcher runs `go mod download -json` with a fixed environment.
type goModuleFetcher struct {
	env []string
	// dir is the working directory of the go command, outside any module,
	// so that no go.mod or go.work of the caller is read or rewritten.
	dir string
}

// goEnvKeys are the variables a production run sets itself. Any value the
// caller's environment gives them is dropped, and GOENV=off keeps the go
// command from reading them back from the user's go env file: cmd/go falls
// back to that file whenever a variable is unset or empty.
var goEnvKeys = []string{
	"GOPROXY", "GOSUMDB", "GONOSUMDB", "GONOPROXY", "GOPRIVATE", "GOINSECURE",
	"GOFLAGS", "GOENV", "GOWORK", "GO111MODULE", "GOTOOLCHAIN", "GOVCS",
}

// productionGoEnv is the environment of every go command a production run
// starts: the public proxy only, the public checksum database always, and
// nothing from the caller that could turn either off. GOTOOLCHAIN=auto
// because `go mod download` refuses a module whose go.mod requires a newer Go
// than the running one: the go command then fetches that toolchain through
// the same proxy and checksum database, where `local` would fail the run
// whenever an upstream release is built with a newer Go than this module's.
func productionGoEnv() []string {
	return goEnv(os.Environ(), map[string]string{
		"GOPROXY":     goProxy,
		"GOSUMDB":     sumDB,
		"GONOSUMDB":   "",
		"GONOPROXY":   "",
		"GOPRIVATE":   "",
		"GOINSECURE":  "",
		"GOFLAGS":     "",
		"GOENV":       "off",
		"GOWORK":      "off",
		"GO111MODULE": "on",
		"GOTOOLCHAIN": "auto",
	})
}

// goEnv returns base without any of goEnvKeys, then the given values.
func goEnv(base []string, values map[string]string) []string {
	var env []string
	for _, entry := range base {
		key, _, _ := strings.Cut(entry, "=")
		if !containsFold(goEnvKeys, key) {
			env = append(env, entry)
		}
	}
	for _, key := range goEnvKeys {
		if value, ok := values[key]; ok {
			env = append(env, key+"="+value)
		}
	}
	return env
}

func containsFold(list []string, s string) bool {
	for _, item := range list {
		if strings.EqualFold(item, s) {
			return true
		}
	}
	return false
}

type downloadResult struct {
	Path    string
	Version string
	Error   string
	Zip     string
	Sum     string
}

func (f *goModuleFetcher) download(ctx context.Context, modules []ModuleVersion) (map[ModuleVersion]string, error) {
	if len(modules) == 0 {
		return map[ModuleVersion]string{}, nil
	}
	args := []string{"mod", "download", "-json"}
	for _, m := range modules {
		args = append(args, m.String())
	}
	cmd := exec.CommandContext(ctx, "go", args...)
	cmd.Env = f.env
	cmd.Dir = f.dir
	var stdout, stderr bytes.Buffer
	cmd.Stdout = &stdout
	cmd.Stderr = &stderr
	runErr := cmd.Run()

	zips := map[ModuleVersion]string{}
	var problems []error
	decoder := json.NewDecoder(&stdout)
	for {
		var result downloadResult
		err := decoder.Decode(&result)
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return nil, fmt.Errorf("go mod download: unreadable output: %w\n%s", err, stderr.String())
		}
		mv := ModuleVersion{Path: result.Path, Version: result.Version}
		if result.Error != "" {
			problems = append(problems, fmt.Errorf("%s: %s", mv, result.Error))
			continue
		}
		zips[mv] = result.Zip
	}
	if len(problems) > 0 {
		return nil, errors.Join(problems...)
	}
	if runErr != nil {
		return nil, fmt.Errorf("go mod download: %w\n%s", runErr, stderr.String())
	}
	for _, m := range modules {
		if zips[m] == "" {
			return nil, fmt.Errorf("go mod download reported no zip for %s", m)
		}
	}
	return zips, nil
}

// goModulePackages downloads every module linked into the binary and turns
// each into a package with its candidate license files. The zip of each
// module is hashed here, whatever state the module cache is in, and must
// give the h1: sum the binary records for it: the files read afterwards come
// from that verified zip, never from the extracted cache directory.
func goModulePackages(ctx context.Context, fetcher moduleFetcher, binary *Binary) ([]*Package, error) {
	linked := make([]ModuleVersion, 0, len(binary.Modules))
	for _, m := range binary.Modules {
		linked = append(linked, m.Linked())
	}
	zips, err := fetcher.download(ctx, linked)
	if err != nil {
		return nil, err
	}

	var packages []*Package
	var problems []error
	for _, m := range binary.Modules {
		mv := m.Linked()
		zipPath := zips[mv]
		sum, err := dirhash.HashZip(zipPath, dirhash.Hash1)
		if err != nil {
			problems = append(problems, fmt.Errorf("%s: hashing %s: %w", mv, zipPath, err))
			continue
		}
		if sum != m.Sum {
			problems = append(problems, fmt.Errorf("%s: the download hashes to %s, the binary records %s", mv, sum, m.Sum))
			continue
		}
		files, err := zipCandidates(zipPath, mv)
		if err != nil {
			problems = append(problems, fmt.Errorf("%s: %w", mv, err))
			continue
		}
		source, err := proxyZipURL(mv)
		if err != nil {
			problems = append(problems, err)
			continue
		}
		pkg := &Package{
			Ecosystem: ecosystemGo,
			Name:      mv.Path,
			Version:   mv.Version,
			SourceURL: source,
			Files:     files,
		}
		if m.Replacement != nil {
			required := m.Required
			pkg.Replaces = &required
		}
		packages = append(packages, pkg)
	}
	return packages, errors.Join(problems...)
}

// zipCandidates reads the license and notice files of a module zip. Every
// entry must sit under the module@version/ prefix of the zip format.
func zipCandidates(zipPath string, mv ModuleVersion) ([]File, error) {
	reader, err := zip.OpenReader(zipPath)
	if err != nil {
		return nil, err
	}
	defer func() { _ = reader.Close() }()

	prefix := mv.Path + "@" + mv.Version + "/"
	var files []File
	for _, entry := range reader.File {
		name, found := strings.CutPrefix(entry.Name, prefix)
		if !found {
			return nil, fmt.Errorf("zip entry %s is outside %s", entry.Name, prefix)
		}
		if entry.FileInfo().IsDir() || !isCandidate(name) {
			continue
		}
		content, err := readZipEntry(entry)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", name, err)
		}
		files = append(files, File{Path: name, Content: content})
	}
	return files, nil
}

func readZipEntry(entry *zip.File) ([]byte, error) {
	if entry.UncompressedSize64 > maxCandidateSize {
		return nil, fmt.Errorf("%d bytes, more than a license file holds", entry.UncompressedSize64)
	}
	rc, err := entry.Open()
	if err != nil {
		return nil, err
	}
	defer func() { _ = rc.Close() }()
	return readLimited(rc)
}

// proxyZipURL is the address of the module zip on the Go module proxy: the
// exact source the binary was built from, which an MPL-2.0 entry cites.
func proxyZipURL(mv ModuleVersion) (string, error) {
	escapedPath, err := module.EscapePath(mv.Path)
	if err != nil {
		return "", fmt.Errorf("%s: %w", mv, err)
	}
	escapedVersion, err := module.EscapeVersion(mv.Version)
	if err != nil {
		return "", fmt.Errorf("%s: %w", mv, err)
	}
	return goProxy + "/" + escapedPath + "/@v/" + escapedVersion + ".zip", nil
}
