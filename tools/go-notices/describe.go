package main

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"sort"
	"strings"
)

// environment is everything a run reaches outside its inputs: the module
// downloads, HTTP, the classifier and the policy. Tests replace the first
// three.
type environment struct {
	modules    moduleFetcher
	http       *httpFetcher
	classifier identifier
	policy     *policy
}

// Notice is the content of one THIRD_PARTY.md.
type Notice struct {
	Title     string
	Name      string
	Version   string
	GOOS      string
	GOARCH    string
	GoVersion string
	Main      ModuleVersion
	Cgo       *CgoBuild
	CgoTexts  []RuntimeText
	Stdlib    Text
	StdlibURL string
	Npm       *NpmOrigin
	Groups    []Group
	// DeclaredOnly are the npm packages that ship no license file.
	DeclaredOnly []*Package
	ModuleCount  int
	// GoModuleCount and NpmPackageCount are the packages the notice covers.
	GoModuleCount   int
	NpmPackageCount int
}

// RuntimeText is a fetched and verified text of a cgo declaration.
type RuntimeText struct {
	PinnedText
	Text string
}

// NpmOrigin says which lockfile the npm packages come from.
type NpmOrigin struct {
	Repository string
	Revision   string
	Lockfile   string
	Count      int
}

// describe builds the notice of one component binary.
func (e *environment) describe(ctx context.Context, component Component, path string, pins map[string]string) (*Notice, error) {
	binary, err := readBinary(path)
	if err != nil {
		return nil, err
	}
	version, err := binary.componentVersion(component.Version)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	pin, ok := pins[component.Pin]
	if !ok {
		return nil, fmt.Errorf("bundled-versions.json has no %s pin", component.Pin)
	}
	if !sameRelease(version, pin) {
		return nil, fmt.Errorf("%s is %s while bundled-versions.json pins %s: run setup-binaries again", path, version, pin)
	}

	notice := &Notice{
		Title:       component.Title,
		Name:        component.Name,
		Version:     version,
		GOOS:        binary.GOOS,
		GOARCH:      binary.GOARCH,
		GoVersion:   binary.GoVersion,
		Main:        binary.Main,
		ModuleCount: len(binary.Modules),
	}

	var problems []error
	if binary.Cgo {
		texts, err := e.cgoTexts(ctx, component, binary)
		if err != nil {
			problems = append(problems, err)
		} else {
			notice.Cgo = component.cgoFor(binary.GOOS)
			notice.CgoTexts = texts
		}
	}

	notice.StdlibURL = "https://github.com/golang/go/blob/" + binary.GoVersion + "/LICENSE"
	stdlib := &Package{Ecosystem: ecosystemGo, Name: "std", Version: binary.GoVersion, SourceURL: "https://github.com/golang/go/tree/" + binary.GoVersion}
	licenseURL := fmt.Sprintf("https://%s/golang/go/%s/LICENSE", githubRawHost, binary.GoVersion)
	if content, err := e.http.get(ctx, licenseURL, githubRawHost); err != nil {
		problems = append(problems, fmt.Errorf("the Go standard library: %w", err))
	} else {
		stdlib.Files = []File{{Path: "LICENSE", Content: content}}
	}

	packages, err := goModulePackages(ctx, e.modules, binary)
	if err != nil {
		problems = append(problems, err)
	}

	if component.Npm != nil {
		npm, origin, err := e.npmBundle(ctx, *component.Npm, binary.Revision)
		if err != nil {
			problems = append(problems, err)
		} else {
			packages = append(packages, npm...)
			notice.Npm = origin
		}
	}
	if len(problems) > 0 {
		return nil, errors.Join(problems...)
	}

	stdlibReview, err := e.policy.review([]*Package{stdlib}, e.classifier)
	if err != nil {
		problems = append(problems, err)
	} else if len(stdlibReview.Texts) != 1 {
		problems = append(problems, fmt.Errorf("the Go standard library: expected its LICENSE alone, kept %d texts", len(stdlibReview.Texts)))
	} else {
		notice.Stdlib = stdlibReview.Texts[0]
	}
	review, err := e.policy.review(packages, e.classifier)
	if err != nil {
		problems = append(problems, err)
	}
	if len(problems) > 0 {
		return nil, errors.Join(problems...)
	}

	notice.Groups = groupTexts(review.Texts)
	notice.DeclaredOnly = review.DeclaredOnly
	for _, pkg := range packages {
		switch pkg.Ecosystem {
		case ecosystemGo:
			notice.GoModuleCount++
		case ecosystemNpm:
			notice.NpmPackageCount++
		}
	}
	return notice, nil
}

// cgoTexts checks a cgo build against the declaration of its GOOS and
// returns the runtime texts it declares, each verified against its sha256.
func (e *environment) cgoTexts(ctx context.Context, component Component, binary *Binary) ([]RuntimeText, error) {
	path := binary.File
	build := component.cgoFor(binary.GOOS)
	if build == nil {
		return nil, fmt.Errorf("%s is built with cgo for %s, which the configuration does not declare: review what it links", path, binary.GOOS)
	}
	if build.ToolchainMarker != "" {
		content, err := os.ReadFile(path)
		if err != nil {
			return nil, err
		}
		if !bytes.Contains(content, []byte(build.ToolchainMarker)) {
			return nil, fmt.Errorf("%s does not name the toolchain %q its cgo declaration describes: review what it links", path, build.ToolchainMarker)
		}
	}
	texts := make([]RuntimeText, 0, len(build.Texts))
	for _, pinned := range build.Texts {
		content, err := e.http.get(ctx, pinned.URL, githubRawHost)
		if err != nil {
			return nil, err
		}
		digest := sha256.Sum256(content)
		if hex.EncodeToString(digest[:]) != pinned.SHA256 {
			return nil, fmt.Errorf("%s: %s no longer has the reviewed sha256 %s", pinned.Title, pinned.URL, pinned.SHA256)
		}
		texts = append(texts, RuntimeText{PinnedText: pinned, Text: normalizeText(content)})
	}
	return texts, nil
}

// npmBundle reads the lockfile of an embedded bundle at the revision the
// binary was built from, and its production packages.
func (e *environment) npmBundle(ctx context.Context, source NpmSource, revision string) ([]*Package, *NpmOrigin, error) {
	lockURL, err := lockfileURL(source, revision)
	if err != nil {
		return nil, nil, err
	}
	lockData, err := e.http.get(ctx, lockURL, githubRawHost)
	if err != nil {
		return nil, nil, err
	}
	packages, err := npmPackages(ctx, e.http, lockData)
	if err != nil {
		return nil, nil, err
	}
	origin := &NpmOrigin{Repository: source.Repository, Revision: revision, Lockfile: source.Lockfile, Count: len(packages)}
	return packages, origin, nil
}

// Group is one text and every package file that ships it.
type Group struct {
	Licenses []string
	Notice   bool
	Text     string
	Entries  []Entry
}

// Entry is one package file whose text a group prints.
type Entry struct {
	Package *Package
	Path    string
}

// Heading names the licenses of a group, or says it is a notice.
func (g Group) Heading() string {
	licenses := strings.Join(g.Licenses, ", ")
	switch {
	case g.Notice && licenses == "":
		return "Notice"
	case g.Notice:
		return "Notice, " + licenses
	default:
		return licenses
	}
}

// groupTexts merges the files whose texts are identical once line endings
// are normalized. Texts differing by a single copyright line stay apart, so
// no copyright notice is lost. License groups come first, then notices,
// each ordered by heading and by their first package.
func groupTexts(texts []Text) []Group {
	byText := map[string]*Group{}
	var order []*Group
	for _, text := range texts {
		normalized := normalizeText(text.File.Content)
		group, ok := byText[normalized]
		if !ok {
			group = &Group{Text: normalized, Notice: true}
			byText[normalized] = group
			order = append(order, group)
		}
		group.Notice = group.Notice && text.Notice
		group.Licenses = mergeLicenses(group.Licenses, text.Licenses)
		group.Entries = append(group.Entries, Entry{Package: text.Package, Path: text.File.Path})
	}

	groups := make([]Group, 0, len(order))
	for _, group := range order {
		sort.Slice(group.Entries, func(i, j int) bool {
			a, b := group.Entries[i], group.Entries[j]
			if a.Package.sortKey() != b.Package.sortKey() {
				return a.Package.sortKey() < b.Package.sortKey()
			}
			return a.Path < b.Path
		})
		groups = append(groups, *group)
	}
	sort.SliceStable(groups, func(i, j int) bool {
		a, b := groups[i], groups[j]
		if a.Notice != b.Notice {
			return !a.Notice
		}
		if a.Heading() != b.Heading() {
			return a.Heading() < b.Heading()
		}
		return entryKey(a.Entries[0]) < entryKey(b.Entries[0])
	})
	return groups
}

func entryKey(e Entry) string {
	return e.Package.sortKey() + "\x00" + e.Path
}

func mergeLicenses(a, b []string) []string {
	set := map[string]bool{}
	for _, license := range append(append([]string(nil), a...), b...) {
		set[license] = true
	}
	merged := make([]string, 0, len(set))
	for license := range set {
		merged = append(merged, license)
	}
	sort.Strings(merged)
	return merged
}
