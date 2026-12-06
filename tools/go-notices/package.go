package main

import (
	"bytes"
	"fmt"
	"io"
	"regexp"
	"strings"
)

const (
	ecosystemGo  = "go"
	ecosystemNpm = "npm"
)

// maxCandidateSize bounds a single license or notice file. The largest
// legitimate ones, NOTICE files that aggregate the notices of a whole
// dependency tree, stay far below it.
const maxCandidateSize = 4 << 20

// candidatePattern is the license file pattern of go-licenses without its
// README alternative: a README describes a project, it does not license it.
var candidatePattern = regexp.MustCompile(`^(?i)((UN)?LICEN(S|C)E|COPYING|NOTICE)`)

var noticePattern = regexp.MustCompile(`^(?i)NOTICE`)

// codeExtensions are the extensions of source and data files. A file such as
// License.mjs, the OpenAPI license object of an npm package, matches the
// name pattern without being a license.
var codeExtensions = map[string]bool{
	".go": true, ".js": true, ".cjs": true, ".mjs": true, ".jsx": true,
	".ts": true, ".cts": true, ".mts": true, ".tsx": true, ".map": true,
	".json": true, ".css": true, ".scss": true, ".vue": true, ".svelte": true,
	".html": true, ".htm": true, ".py": true, ".rb": true, ".rs": true,
	".c": true, ".h": true, ".cc": true, ".cpp": true, ".java": true, ".sh": true,
}

// Package is a Go module or an npm package whose code a component carries.
type Package struct {
	Ecosystem string
	Name      string
	Version   string
	// Replaces is the module go.mod requires, when this one replaces it.
	Replaces *ModuleVersion
	// SourceURL is the exact archive the package was verified from.
	SourceURL string
	Files     []File
	// Declared is the license expression of an npm package.json, used only
	// when the package ships no license file.
	Declared string
}

// File is a license or notice file of a package, by its path from the
// package root.
type File struct {
	Path    string
	Content []byte
}

// Label names the package the way the notice lists it.
func (p *Package) Label() string {
	if p.Replaces != nil {
		return fmt.Sprintf("`%s` %s => `%s` %s", p.Replaces.Path, p.Replaces.Version, p.Name, p.Version)
	}
	return fmt.Sprintf("`%s` %s", p.Name, p.Version)
}

func (p *Package) sortKey() string {
	return p.Ecosystem + "\x00" + p.Name + "\x00" + p.Version
}

// isCandidate reports whether a path inside a package is a license or
// notice file to ship. Anything under a testdata directory is test input,
// never part of what a build links.
func isCandidate(path string) bool {
	segments := strings.Split(path, "/")
	for _, dir := range segments[:len(segments)-1] {
		if dir == "testdata" {
			return false
		}
	}
	base := segments[len(segments)-1]
	if dot := strings.LastIndexByte(base, '.'); dot > 0 && codeExtensions[strings.ToLower(base[dot:])] {
		return false
	}
	return candidatePattern.MatchString(base)
}

func isNotice(path string) bool {
	return noticePattern.MatchString(path[strings.LastIndex(path, "/")+1:])
}

func readLimited(r io.Reader) ([]byte, error) {
	content, err := io.ReadAll(io.LimitReader(r, maxCandidateSize+1))
	if err != nil {
		return nil, err
	}
	if len(content) > maxCandidateSize {
		return nil, fmt.Errorf("more than %d bytes, more than a license file holds", maxCandidateSize)
	}
	return content, nil
}

// normalizeText gives the form texts are compared and printed in: line
// endings normalized to \n and the trailing blank lines dropped, nothing
// else touched, so that two texts differing by a copyright line stay apart.
func normalizeText(content []byte) string {
	text := bytes.ReplaceAll(content, []byte("\r\n"), []byte("\n"))
	text = bytes.ReplaceAll(text, []byte("\r"), []byte("\n"))
	return strings.TrimRight(string(text), "\n \t") + "\n"
}
