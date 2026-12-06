package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha512"
	"encoding/base64"
	"io"
	"strings"
	"testing"
)

func tarball(t *testing.T, files map[string]string) []byte {
	t.Helper()
	var buffer bytes.Buffer
	gz := gzip.NewWriter(&buffer)
	writer := tar.NewWriter(gz)
	for name, content := range files {
		header := &tar.Header{Name: name, Mode: 0o644, Size: int64(len(content)), Typeflag: tar.TypeReg}
		if err := writer.WriteHeader(header); err != nil {
			t.Fatal(err)
		}
		if _, err := writer.Write([]byte(content)); err != nil {
			t.Fatal(err)
		}
	}
	if err := writer.Close(); err != nil {
		t.Fatal(err)
	}
	if err := gz.Close(); err != nil {
		t.Fatal(err)
	}
	return buffer.Bytes()
}

func integrity(content []byte) string {
	digest := sha512.Sum512(content)
	return "sha512-" + base64.StdEncoding.EncodeToString(digest[:])
}

func TestProductionPackagesLeavesTheDevTreeOut(t *testing.T) {
	lock := `{
	  "lockfileVersion": 3,
	  "packages": {
	    "": {"name": "app"},
	    "node_modules/vue": {"version": "3.5.0", "resolved": "https://registry.npmjs.org/vue/-/vue-3.5.0.tgz", "integrity": "sha512-a"},
	    "node_modules/esbuild": {"version": "0.28.0", "resolved": "https://registry.npmjs.org/esbuild/-/esbuild-0.28.0.tgz", "integrity": "sha512-b", "dev": true},
	    "node_modules/a/node_modules/vue": {"version": "3.5.0", "resolved": "https://registry.npmjs.org/vue/-/vue-3.5.0.tgz", "integrity": "sha512-a"},
	    "node_modules/b/node_modules/@scope/pkg": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/@scope/pkg/-/pkg-1.0.0.tgz", "integrity": "sha512-c"},
	    "node_modules/alias": {"name": "real", "version": "2.0.0", "resolved": "https://registry.npmjs.org/real/-/real-2.0.0.tgz", "integrity": "sha512-d"}
	  }
	}`
	packages, err := productionPackages([]byte(lock))
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, p := range packages {
		names = append(names, p.Name+"@"+p.Version)
	}
	if got, want := strings.Join(names, " "), "@scope/pkg@1.0.0 real@2.0.0 vue@3.5.0"; got != want {
		t.Fatalf("got %s, want %s", got, want)
	}
}

func TestProductionPackagesRefusesWhatHasNoVerifiableTarball(t *testing.T) {
	for name, entry := range map[string]string{
		"a link":            `"node_modules/a": {"version": "1.0.0", "link": true, "resolved": "packages/a"}`,
		"no integrity":      `"node_modules/a": {"version": "1.0.0", "resolved": "https://registry.npmjs.org/a/-/a-1.0.0.tgz"}`,
		"a workspace entry": `"packages/a": {"version": "1.0.0"}`,
		"a bundled entry":   `"node_modules/c/node_modules/bundled": {"version": "1.0.0", "inBundle": true}`,
	} {
		t.Run(name, func(t *testing.T) {
			lock := `{"lockfileVersion": 3, "packages": {"": {}, ` + entry + `}}`
			if _, err := productionPackages([]byte(lock)); err == nil {
				t.Fatal("accepted")
			}
		})
	}
	if _, err := productionPackages([]byte(`{"lockfileVersion": 1, "dependencies": {}}`)); err == nil {
		t.Fatal("accepted a version 1 lockfile")
	}
}

func lockWith(name, version, resolved, sri string) string {
	return `{"lockfileVersion": 3, "packages": {"": {}, "node_modules/` + name + `": {"version": "` + version +
		`", "resolved": "` + resolved + `", "integrity": "` + sri + `"}}}`
}

func TestNpmPackagesVerifiesEachTarball(t *testing.T) {
	const resolved = "https://registry.npmjs.org/p/-/p-1.0.0.tgz"
	archive := tarball(t, map[string]string{
		"package/LICENSE":               "mit text",
		"package/package.json":          `{"name": "p", "license": "MIT"}`,
		"package/src/License.mjs":       "export class License {}",
		"package/test/testdata/LICENSE": "gpl text",
	})
	fetcher := memoryFetcher(map[string]string{resolved: string(archive)})

	packages, err := npmPackages(context.Background(), fetcher, []byte(lockWith("p", "1.0.0", resolved, integrity(archive))))
	if err != nil {
		t.Fatal(err)
	}
	if len(packages) != 1 || len(packages[0].Files) != 1 || packages[0].Files[0].Path != "LICENSE" || packages[0].Declared != "MIT" {
		t.Fatalf("got %+v", packages[0])
	}

	tampered := tarball(t, map[string]string{"package/LICENSE": "other"})
	_, err = npmPackages(context.Background(), fetcher, []byte(lockWith("p", "1.0.0", resolved, integrity(tampered))))
	if err == nil || !strings.Contains(err.Error(), "integrity") {
		t.Fatalf("want an integrity mismatch, got %v", err)
	}

	const elsewhere = "https://example.com/p-1.0.0.tgz"
	_, err = npmPackages(context.Background(), memoryFetcher(map[string]string{elsewhere: string(archive)}),
		[]byte(lockWith("p", "1.0.0", elsewhere, integrity(archive))))
	if err == nil || !strings.Contains(err.Error(), "registry.npmjs.org") {
		t.Fatalf("want another host refused, got %v", err)
	}

	_, err = npmPackages(context.Background(), fetcher, []byte(lockWith("p", "1.0.0", resolved, "sha1-AAAA")))
	if err == nil || !strings.Contains(err.Error(), "sha512") {
		t.Fatalf("want a sha1 integrity refused, got %v", err)
	}
}

func TestDeclaredLicenseReadsEveryPackageJSONForm(t *testing.T) {
	for manifest, want := range map[string]string{
		`{"license": "MIT"}`:                                       "MIT",
		`{"license": "(MPL-2.0 OR Apache-2.0)"}`:                   "(MPL-2.0 OR Apache-2.0)",
		`{"license": {"type": "BSD-3-Clause", "url": "x"}}`:        "BSD-3-Clause",
		`{"licenses": [{"type": "MIT"}, {"type": "Apache-2.0"}]}`:  "(MIT) OR (Apache-2.0)",
		`{"name": "no license"}`:                                   "",
		`{"license": "MIT", "licenses": [{"type": "Apache-2.0"}]}`: "(MIT) OR (Apache-2.0)",
	} {
		got, err := declaredLicense([]byte(manifest))
		if err != nil || got != want {
			t.Errorf("%s: got %q, %v; want %q", manifest, got, err, want)
		}
	}
}

func TestLockfileURLPinsTheBuildCommit(t *testing.T) {
	source := NpmSource{Repository: "axllent/mailpit", Lockfile: "package-lock.json"}
	const revision = "17a70ba7a87dc96c04646a59493389ec17af5cfb"
	got, err := lockfileURL(source, revision)
	if err != nil || got != "https://raw.githubusercontent.com/axllent/mailpit/"+revision+"/package-lock.json" {
		t.Fatalf("got %q, %v", got, err)
	}
	for _, revision := range []string{"", "main", "v1.31.1", "17a70ba"} {
		if _, err := lockfileURL(source, revision); err == nil {
			t.Errorf("%q: accepted", revision)
		}
	}
}

func TestBoundedReaderStopsATarballThatUnpacksTooFar(t *testing.T) {
	archive := tarball(t, map[string]string{
		"package/package.json": `{"name": "p", "license": "MIT"}`,
		"package/dist/big.js":  strings.Repeat("0", 4096),
	})
	drain := func(limit int64) error {
		gz, err := gzip.NewReader(bytes.NewReader(archive))
		if err != nil {
			t.Fatal(err)
		}
		reader := tar.NewReader(&boundedReader{r: gz, limit: limit})
		for {
			if _, err := reader.Next(); err != nil {
				if err == io.EOF {
					return nil
				}
				return err
			}
		}
	}
	if err := drain(1 << 20); err != nil {
		t.Fatalf("refused a tarball under the bound: %v", err)
	}
	if err := drain(2048); err == nil || !strings.Contains(err.Error(), "unpacks to more than 2048 bytes") {
		t.Fatalf("got %v", err)
	}
}
