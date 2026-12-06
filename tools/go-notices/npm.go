package main

import (
	"archive/tar"
	"bytes"
	"compress/gzip"
	"context"
	"crypto/sha512"
	"crypto/subtle"
	"encoding/base64"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/url"
	"regexp"
	"sort"
	"strings"
	"sync"
)

const (
	githubRawHost = "raw.githubusercontent.com"
	npmRegistry   = "registry.npmjs.org"
)

var revisionPattern = regexp.MustCompile(`^[0-9a-f]{40}([0-9a-f]{24})?$`)

// lockfile is the part of an npm package-lock.json, version 2 or 3, that
// names what was installed.
type lockfile struct {
	LockfileVersion int                  `json:"lockfileVersion"`
	Packages        map[string]lockEntry `json:"packages"`
}

type lockEntry struct {
	Name      string `json:"name"`
	Version   string `json:"version"`
	Resolved  string `json:"resolved"`
	Integrity string `json:"integrity"`
	Dev       bool   `json:"dev"`
	Link      bool   `json:"link"`
	InBundle  bool   `json:"inBundle"`
}

// npmPackage is one tarball a lockfile installs outside its dev tree.
type npmPackage struct {
	Name      string
	Version   string
	Resolved  string
	Integrity string
}

// productionPackages lists the packages of a lockfile that are not marked
// dev, the closure of the production dependencies. It is a superset of what
// a bundler keeps, which is the safe direction for a notice. A package
// installed inside another one's tarball, inBundle, fails: its license may
// live only in a nested package.json that no review reads. A linked
// workspace package has no tarball to verify and fails too, as does an
// entry without its resolved URL or integrity.
func productionPackages(data []byte) ([]npmPackage, error) {
	var lock lockfile
	if err := json.Unmarshal(data, &lock); err != nil {
		return nil, fmt.Errorf("package-lock.json: %w", err)
	}
	if lock.LockfileVersion < 2 || lock.Packages == nil {
		return nil, fmt.Errorf("package-lock.json: lockfileVersion %d has no packages map", lock.LockfileVersion)
	}

	seen := map[string]bool{}
	var packages []npmPackage
	var problems []error
	for key, entry := range lock.Packages {
		if key == "" || entry.Dev {
			continue
		}
		if entry.InBundle {
			problems = append(problems, fmt.Errorf("%s: a bundled dependency, whose own package.json no review reads", key))
			continue
		}
		if !strings.HasPrefix(key, "node_modules/") && !strings.Contains(key, "/node_modules/") {
			problems = append(problems, fmt.Errorf("%s: a workspace package, not an installed tarball", key))
			continue
		}
		name := entry.Name
		if name == "" {
			name = key[strings.LastIndex(key, "node_modules/")+len("node_modules/"):]
		}
		if entry.Link {
			problems = append(problems, fmt.Errorf("%s: a linked package has no tarball to verify", key))
			continue
		}
		if entry.Version == "" || entry.Resolved == "" || entry.Integrity == "" {
			problems = append(problems, fmt.Errorf("%s: the lockfile gives no version, resolved URL or integrity", key))
			continue
		}
		id := name + "@" + entry.Version + " " + entry.Resolved
		if seen[id] {
			continue
		}
		seen[id] = true
		packages = append(packages, npmPackage{Name: name, Version: entry.Version, Resolved: entry.Resolved, Integrity: entry.Integrity})
	}
	if len(problems) > 0 {
		return nil, errors.Join(problems...)
	}
	sort.Slice(packages, func(i, j int) bool {
		if packages[i].Name != packages[j].Name {
			return packages[i].Name < packages[j].Name
		}
		return packages[i].Version < packages[j].Version
	})
	return packages, nil
}

// lockfileURL is the lockfile at the exact commit the binary was built from.
func lockfileURL(source NpmSource, revision string) (string, error) {
	if !revisionPattern.MatchString(revision) {
		return "", fmt.Errorf("the build information records no commit to read %s at (vcs.revision %q)", source.Lockfile, revision)
	}
	return fmt.Sprintf("https://%s/%s/%s/%s", githubRawHost, source.Repository, revision, source.Lockfile), nil
}

// npmPackages downloads the production packages of a lockfile, verifies
// each tarball against the integrity the lockfile records, and reads its
// license and notice files.
func npmPackages(ctx context.Context, fetcher *httpFetcher, lockData []byte) ([]*Package, error) {
	locked, err := productionPackages(lockData)
	if err != nil {
		return nil, err
	}

	packages := make([]*Package, len(locked))
	problems := make([]error, len(locked))
	var wg sync.WaitGroup
	limit := make(chan struct{}, 8)
	for i, entry := range locked {
		wg.Add(1)
		go func() {
			defer wg.Done()
			limit <- struct{}{}
			defer func() { <-limit }()
			pkg, err := npmTarballPackage(ctx, fetcher, entry)
			if err != nil {
				problems[i] = fmt.Errorf("npm %s@%s: %w", entry.Name, entry.Version, err)
				return
			}
			packages[i] = pkg
		}()
	}
	wg.Wait()
	if err := errors.Join(problems...); err != nil {
		return nil, err
	}
	return packages, nil
}

func npmTarballPackage(ctx context.Context, fetcher *httpFetcher, entry npmPackage) (*Package, error) {
	resolved, err := url.Parse(entry.Resolved)
	if err != nil {
		return nil, err
	}
	if resolved.Scheme != "https" || resolved.Host != npmRegistry {
		return nil, fmt.Errorf("resolved from %s, not from https://%s", entry.Resolved, npmRegistry)
	}
	expected, err := sha512Integrity(entry.Integrity)
	if err != nil {
		return nil, err
	}
	tarball, err := fetcher.get(ctx, entry.Resolved, npmRegistry)
	if err != nil {
		return nil, err
	}
	actual := sha512.Sum512(tarball)
	if subtle.ConstantTimeCompare(actual[:], expected) != 1 {
		return nil, fmt.Errorf("%s does not match the integrity of the lockfile", entry.Resolved)
	}
	files, manifest, err := tarballContents(tarball)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", entry.Resolved, err)
	}
	declared, err := declaredLicense(manifest)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", entry.Resolved, err)
	}
	return &Package{
		Ecosystem: ecosystemNpm,
		Name:      entry.Name,
		Version:   entry.Version,
		SourceURL: entry.Resolved,
		Files:     files,
		Declared:  declared,
	}, nil
}

// declaredLicense reads the license expression of a package.json: the SPDX
// `license` string, or the legacy object and `licenses` list, whose entries
// are alternatives.
func declaredLicense(manifest []byte) (string, error) {
	if manifest == nil {
		return "", nil
	}
	var fields struct {
		License  json.RawMessage   `json:"license"`
		Licenses []json.RawMessage `json:"licenses"`
	}
	if err := json.Unmarshal(manifest, &fields); err != nil {
		return "", fmt.Errorf("package.json: %w", err)
	}
	var alternatives []string
	for _, raw := range append([]json.RawMessage{fields.License}, fields.Licenses...) {
		if len(raw) == 0 || string(raw) == "null" {
			continue
		}
		var name string
		if err := json.Unmarshal(raw, &name); err != nil {
			var object struct {
				Type string `json:"type"`
			}
			if err := json.Unmarshal(raw, &object); err != nil {
				return "", fmt.Errorf("package.json: unreadable license %s", raw)
			}
			name = object.Type
		}
		if strings.TrimSpace(name) != "" {
			alternatives = append(alternatives, strings.TrimSpace(name))
		}
	}
	if len(alternatives) == 1 {
		return alternatives[0], nil
	}
	for i, alternative := range alternatives {
		alternatives[i] = "(" + alternative + ")"
	}
	return strings.Join(alternatives, " OR "), nil
}

// sha512Integrity extracts the sha512 digest of a Subresource Integrity
// value. A lockfile that records only a weaker algorithm is refused.
func sha512Integrity(integrity string) ([]byte, error) {
	for _, field := range strings.Fields(integrity) {
		encoded, found := strings.CutPrefix(field, "sha512-")
		if !found {
			continue
		}
		if i := strings.IndexByte(encoded, '?'); i >= 0 {
			encoded = encoded[:i]
		}
		digest, err := base64.StdEncoding.DecodeString(encoded)
		if err != nil || len(digest) != sha512.Size {
			return nil, fmt.Errorf("integrity %q holds no valid sha512 digest", integrity)
		}
		return digest, nil
	}
	return nil, fmt.Errorf("integrity %q holds no sha512 digest", integrity)
}

// maxUnpackedSize bounds what one npm tarball may unpack to. The largest
// package Mailpit bundles, bootstrap, unpacks to about 9 MiB. The bound keeps
// a compression bomb that matches its locked integrity from stalling a
// generation.
const maxUnpackedSize = 256 << 20

// boundedReader passes at most limit+1 bytes, then fails every read. The
// failure comes with no data, since io.ReadFull drops an error that arrives
// with the bytes it asked for.
type boundedReader struct {
	r     io.Reader
	read  int64
	limit int64
}

func (b *boundedReader) Read(p []byte) (int, error) {
	if b.read > b.limit {
		return 0, fmt.Errorf("the tarball unpacks to more than %d bytes", b.limit)
	}
	if left := b.limit + 1 - b.read; int64(len(p)) > left {
		p = p[:left]
	}
	n, err := b.r.Read(p)
	b.read += int64(n)
	return n, err
}

// tarballContents reads the license and notice files of an npm tarball and
// its package.json. Every entry sits under one top directory, package/ for
// nearly all of them, which is stripped.
func tarballContents(tarball []byte) ([]File, []byte, error) {
	gz, err := gzip.NewReader(bytes.NewReader(tarball))
	if err != nil {
		return nil, nil, err
	}
	defer func() { _ = gz.Close() }()
	reader := tar.NewReader(&boundedReader{r: gz, limit: maxUnpackedSize})
	var files []File
	var manifest []byte
	for {
		header, err := reader.Next()
		if errors.Is(err, io.EOF) {
			break
		}
		if err != nil {
			return nil, nil, err
		}
		if header.Typeflag != tar.TypeReg {
			continue
		}
		name := strings.TrimPrefix(header.Name, "./")
		_, rel, found := strings.Cut(name, "/")
		if !found || !isRelativeSlashPath(rel) {
			continue
		}
		if rel == "package.json" {
			if manifest, err = readLimited(reader); err != nil {
				return nil, nil, fmt.Errorf("%s: %w", rel, err)
			}
			continue
		}
		if !isCandidate(rel) {
			continue
		}
		content, err := readLimited(reader)
		if err != nil {
			return nil, nil, fmt.Errorf("%s: %w", rel, err)
		}
		files = append(files, File{Path: rel, Content: content})
	}
	return files, manifest, nil
}
