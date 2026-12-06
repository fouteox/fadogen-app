package main

import (
	"bytes"
	"context"
	"io"
	"net/http"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"testing"

	"golang.org/x/mod/module"
	modzip "golang.org/x/mod/zip"
)

// The tests below build a real binary from testdata/modules/fixtureapp,
// which requires example.com/fixturelib, served from a file:// module proxy
// that the test assembles from testdata/modules/fixturelib. Nothing reaches
// the network: the proxy is a directory, GOTOOLCHAIN=local keeps the go
// command from fetching a toolchain, and the checksum database, which knows
// nothing of example.com, is turned off by the environment the test injects.

const fixtureModule = "example.com/fixturelib"

// fixtureProxy writes a module proxy holding fixturelib v1.0.0, built from
// the testdata tree, with an optional file replaced by other content.
func fixtureProxy(t *testing.T, override map[string]string) string {
	t.Helper()
	source := t.TempDir()
	copyTree(t, filepath.Join("testdata", "modules", "fixturelib"), source)
	for name, content := range override {
		writeFile(t, filepath.Join(source, filepath.FromSlash(name)), content)
	}

	proxy := t.TempDir()
	dir := filepath.Join(proxy, filepath.FromSlash(fixtureModule), "@v")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		t.Fatal(err)
	}
	version := module.Version{Path: fixtureModule, Version: "v1.0.0"}
	zipFile, err := os.Create(filepath.Join(dir, "v1.0.0.zip"))
	if err != nil {
		t.Fatal(err)
	}
	if err := modzip.CreateFromDir(zipFile, version, source); err != nil {
		t.Fatal(err)
	}
	if err := zipFile.Close(); err != nil {
		t.Fatal(err)
	}
	goMod, err := os.ReadFile(filepath.Join(source, "go.mod"))
	if err != nil {
		t.Fatal(err)
	}
	writeFile(t, filepath.Join(dir, "v1.0.0.mod"), string(goMod))
	writeFile(t, filepath.Join(dir, "v1.0.0.info"), `{"Version":"v1.0.0"}`)
	writeFile(t, filepath.Join(dir, "list"), "v1.0.0\n")
	return proxy
}

func proxyURL(dir string) string {
	slashed := filepath.ToSlash(dir)
	if runtime.GOOS == "windows" {
		return "file:///" + slashed
	}
	return "file://" + slashed
}

// testGoEnv is the production environment with the test's proxy, no
// checksum database and a private, writable module cache.
func testGoEnv(t *testing.T, proxy string) []string {
	t.Helper()
	env := goEnv(os.Environ(), map[string]string{
		"GOPROXY":     proxyURL(proxy),
		"GOSUMDB":     "off",
		"GONOSUMDB":   "",
		"GONOPROXY":   "",
		"GOPRIVATE":   "",
		"GOINSECURE":  "",
		"GOFLAGS":     "-modcacherw",
		"GOENV":       "off",
		"GOWORK":      "off",
		"GO111MODULE": "on",
		"GOTOOLCHAIN": "local",
	})
	return append(env, "GOMODCACHE="+t.TempDir(), "CGO_ENABLED=0")
}

// buildFixture builds fixtureapp against the proxy, with Version set by
// -ldflags -X, and returns the binary. extraGoMod is appended to its go.mod.
func buildFixture(t *testing.T, proxy, extraGoMod string) string {
	t.Helper()
	app := t.TempDir()
	copyTree(t, filepath.Join("testdata", "modules", "fixtureapp"), app)
	if extraGoMod != "" {
		goMod := filepath.Join(app, "go.mod")
		content, err := os.ReadFile(goMod)
		if err != nil {
			t.Fatal(err)
		}
		writeFile(t, goMod, string(content)+extraGoMod)
	}
	binary := filepath.Join(t.TempDir(), "fixtureapp")
	// No -trimpath: the go command leaves -ldflags out of the build
	// information of a trimmed build, and the version is read from there.
	cmd := exec.Command("go", "build", "-mod=mod", "-buildvcs=false",
		"-ldflags=-X main.Version=1.0.0", "-o", binary, ".")
	cmd.Dir = app
	cmd.Env = testGoEnv(t, proxy)
	if out, err := cmd.CombinedOutput(); err != nil {
		t.Fatalf("building the fixture: %v\n%s", err, out)
	}
	return binary
}

func TestDescribeReportsTheLinkedModuleAndItsLicenses(t *testing.T) {
	proxy := fixtureProxy(t, nil)
	binaryPath := buildFixture(t, proxy, "")
	classifier, err := newGoLicensesClassifier()
	if err != nil {
		t.Fatal(err)
	}
	binary, err := readBinary(binaryPath)
	if err != nil {
		t.Fatal(err)
	}
	goLicense := readTestdata(t, "modules/fixturelib/third_party/snappy/LICENSE")
	env := &environment{
		modules: &goModuleFetcher{env: testGoEnv(t, proxy), dir: t.TempDir()},
		http: memoryFetcher(map[string]string{
			"https://raw.githubusercontent.com/golang/go/" + binary.GoVersion + "/LICENSE": goLicense,
		}),
		classifier: classifier,
		policy:     testPolicy(),
	}
	component := Component{
		Name: "fixture", Title: "Fixture", Binary: "fixtureapp", Pin: "fixture",
		Version: VersionSource{Ldflag: "main.Version"},
	}

	notice, err := env.describe(context.Background(), component, binaryPath, map[string]string{"fixture": "1.0.0"})
	if err != nil {
		t.Fatal(err)
	}
	if notice.GoModuleCount != 1 || notice.ModuleCount != 1 {
		t.Fatalf("modules: counted %d, recorded %d, want 1", notice.GoModuleCount, notice.ModuleCount)
	}
	if notice.Version != "1.0.0" || notice.GOOS != runtime.GOOS || notice.GOARCH != runtime.GOARCH {
		t.Fatalf("header: %s %s/%s", notice.Version, notice.GOOS, notice.GOARCH)
	}

	found := map[string]string{}
	for _, group := range notice.Groups {
		for _, entry := range group.Entries {
			found[entry.Path] = group.Heading()
		}
	}
	want := map[string]string{
		"LICENSE":                    "MIT",
		"NOTICE":                     "Notice",
		"third_party/snappy/LICENSE": "BSD-3-Clause",
	}
	if len(found) != len(want) {
		t.Fatalf("files: got %v, want %v", found, want)
	}
	for path, heading := range want {
		if found[path] != heading {
			t.Errorf("%s: got %q, want %q", path, found[path], heading)
		}
	}

	text, err := notice.Render()
	if err != nil {
		t.Fatal(err)
	}
	for _, expected := range []string{
		"Fixture 1.0.0 for " + runtime.GOOS + "/" + runtime.GOARCH,
		"- Go module `example.com/fixturelib` v1.0.0: `LICENSE`",
		"Copyright (c) 2026 The Fixturelib Authors",
		"Copyright (c) 2026 The Vendored Snappy Authors",
		"This product includes software developed for the go-notices tests.",
	} {
		if !strings.Contains(text, expected) {
			t.Errorf("the notice lacks %q", expected)
		}
	}
	if strings.Contains(text, "must never") {
		t.Error("the notice collected a file under testdata")
	}

	_, err = env.describe(context.Background(), component, binaryPath, map[string]string{"fixture": "1.0.1"})
	if err == nil || !strings.Contains(err.Error(), "bundled-versions.json pins 1.0.1") {
		t.Fatalf("want a binary of another release refused, got %v", err)
	}
}

func TestADownloadThatDiffersFromTheLinkedCodeFails(t *testing.T) {
	binaryPath := buildFixture(t, fixtureProxy(t, nil), "")
	binary, err := readBinary(binaryPath)
	if err != nil {
		t.Fatal(err)
	}
	// Same module and version, other content: the proxy now serves code the
	// binary does not contain.
	tampered := fixtureProxy(t, map[string]string{"LICENSE": "Some other text\n"})
	fetcher := &goModuleFetcher{env: testGoEnv(t, tampered), dir: t.TempDir()}

	_, err = goModulePackages(context.Background(), fetcher, binary)
	if err == nil || !strings.Contains(err.Error(), "the binary records") {
		t.Fatalf("want a sum mismatch, got %v", err)
	}
}

func TestADirectoryReplacementFails(t *testing.T) {
	library, err := filepath.Abs(filepath.Join("testdata", "modules", "fixturelib"))
	if err != nil {
		t.Fatal(err)
	}
	binaryPath := buildFixture(t, fixtureProxy(t, nil), "\nreplace example.com/fixturelib => "+filepath.ToSlash(library)+"\n")

	_, err = readBinary(binaryPath)
	if err == nil || !strings.Contains(err.Error(), "replaced by the directory") {
		t.Fatalf("want a refused directory replacement, got %v", err)
	}
}

func testPolicy() *policy {
	return (&Config{Accepted: []string{"MIT", "BSD-3-Clause", "Apache-2.0"}}).policy()
}

func readTestdata(t *testing.T, name string) string {
	t.Helper()
	content, err := os.ReadFile(filepath.Join("testdata", filepath.FromSlash(name)))
	if err != nil {
		t.Fatal(err)
	}
	return string(content)
}

func writeFile(t *testing.T, path, content string) {
	t.Helper()
	if err := os.MkdirAll(filepath.Dir(path), 0o755); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(path, []byte(content), 0o644); err != nil {
		t.Fatal(err)
	}
}

func copyTree(t *testing.T, from, to string) {
	t.Helper()
	err := filepath.WalkDir(from, func(path string, entry os.DirEntry, err error) error {
		if err != nil {
			return err
		}
		rel, err := filepath.Rel(from, path)
		if err != nil {
			return err
		}
		target := filepath.Join(to, rel)
		if entry.IsDir() {
			return os.MkdirAll(target, 0o755)
		}
		content, err := os.ReadFile(path)
		if err != nil {
			return err
		}
		return os.WriteFile(target, content, 0o644)
	})
	if err != nil {
		t.Fatal(err)
	}
}

// memoryTransport answers GET requests from a map of URLs to bodies, and
// 404 for anything else, so that no test opens a socket.
type memoryTransport map[string]string

func (m memoryTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	body, ok := m[req.URL.String()]
	status := http.StatusOK
	if !ok {
		status = http.StatusNotFound
	}
	return &http.Response{
		StatusCode: status,
		Status:     http.StatusText(status),
		Body:       io.NopCloser(bytes.NewReader([]byte(body))),
		Request:    req,
		Header:     http.Header{},
	}, nil
}

func memoryFetcher(bodies map[string]string) *httpFetcher {
	fetcher := newHTTPFetcher(memoryTransport(bodies))
	fetcher.retryDelay = 0
	return fetcher
}
