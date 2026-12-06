package main

import (
	"errors"
	"fmt"
	"strings"
)

// Render writes the notice as Markdown. It refuses a group whose licenses
// include an MPL one unless every package in it names the exact archive of
// its source, which section 3.2 of the MPL-2.0 asks a binary distribution to
// point to.
func (n *Notice) Render() (string, error) {
	var problems []error
	for _, group := range n.Groups {
		if !group.isMPL() {
			continue
		}
		for _, entry := range group.Entries {
			if entry.Package.SourceURL == "" {
				problems = append(problems, fmt.Errorf("%s %s %s is under %s and names no source archive", entry.Package.Ecosystem, entry.Package.Name, entry.Package.Version, group.Heading()))
			}
		}
	}
	for _, pkg := range n.DeclaredOnly {
		if declaresMPL(pkg.Declared) && pkg.SourceURL == "" {
			problems = append(problems, fmt.Errorf("%s %s %s declares %s and names no source archive", pkg.Ecosystem, pkg.Name, pkg.Version, pkg.Declared))
		}
	}
	if len(problems) > 0 {
		return "", errors.Join(problems...)
	}

	var b strings.Builder
	fmt.Fprintf(&b, "# Third-party notices of %s\n\n", n.Title)
	fmt.Fprintf(&b, "%s %s for %s/%s, built with %s from the main module `%s` %s.\n\n",
		n.Title, n.Version, n.GOOS, n.GOARCH, n.GoVersion, n.Main.Path, n.Main.Version)
	fmt.Fprintf(&b, "%s is a Go program: the Go linker puts the code of the Go standard library and of every module it links into the binary. ", n.Title)
	fmt.Fprintf(&b, "The license of %s itself is `licenses/%s/LICENSE`. ", n.Title, n.Name)
	fmt.Fprintf(&b, "Below are the license and notice files of the standard library and of the %d modules that the build information of the binary records, ", n.ModuleCount)
	b.WriteString("each downloaded from the Go module proxy and checked against the sum the binary carries for it.\n\n")
	if n.Npm != nil {
		fmt.Fprintf(&b, "The binary also embeds a web interface bundled from npm packages. Below are as well the files of the %d packages of `%s` that are not marked dev, ",
			n.Npm.Count, n.Npm.Lockfile)
		fmt.Fprintf(&b, "read at commit `%s` of github.com/%s, the commit the binary was built from, each checked against the integrity the lockfile records.\n\n",
			n.Npm.Revision, n.Npm.Repository)
	}
	if n.Cgo != nil {
		fmt.Fprintf(&b, "This build enables cgo. %s\n\n", strings.TrimSpace(n.Cgo.Reason))
	}
	b.WriteString("A text that several packages ship appears once, after the list of the packages and files it comes from.\n\n")

	b.WriteString("## Go standard library\n\n")
	fmt.Fprintf(&b, "The `LICENSE` of the %s release of Go, from %s.\n\n", n.GoVersion, n.StdlibURL)
	writeFenced(&b, normalizeText(n.Stdlib.File.Content))

	for _, text := range n.CgoTexts {
		fmt.Fprintf(&b, "## %s\n\n", text.Title)
		fmt.Fprintf(&b, "From %s.\n\n", text.URL)
		writeFenced(&b, text.Text)
	}

	for _, group := range n.Groups {
		fmt.Fprintf(&b, "## %s\n\n", group.Heading())
		mpl := group.isMPL()
		for _, entry := range group.Entries {
			kind := "Go module"
			if entry.Package.Ecosystem == ecosystemNpm {
				kind = "npm package"
			}
			fmt.Fprintf(&b, "- %s %s: `%s`", kind, entry.Package.Label(), entry.Path)
			if mpl {
				fmt.Fprintf(&b, ", source %s", entry.Package.SourceURL)
			}
			b.WriteString("\n")
		}
		b.WriteString("\n")
		writeFenced(&b, group.Text)
	}

	if len(n.DeclaredOnly) > 0 {
		b.WriteString("## npm packages without a license file\n\n")
		b.WriteString("These packages ship no license or notice file. The license each one is released under is the one its package.json declares.\n\n")
		for _, pkg := range n.DeclaredOnly {
			fmt.Fprintf(&b, "- npm package %s: `%s`", pkg.Label(), pkg.Declared)
			if declaresMPL(pkg.Declared) {
				fmt.Fprintf(&b, ", source %s", pkg.SourceURL)
			}
			b.WriteString("\n")
		}
	}
	return strings.TrimRight(b.String(), "\n") + "\n", nil
}

func declaresMPL(expression string) bool {
	for _, token := range spdxTokens(expression) {
		if strings.HasPrefix(token, "MPL-") {
			return true
		}
	}
	return false
}

func (g Group) isMPL() bool {
	for _, license := range g.Licenses {
		if strings.HasPrefix(license, "MPL-") {
			return true
		}
	}
	return false
}

// writeFenced prints a text in a fenced block whose fence is longer than any
// run of backticks inside it, so that no text can close the block early.
func writeFenced(b *strings.Builder, text string) {
	longest, run := 0, 0
	for _, r := range text {
		if r == '`' {
			run++
			longest = max(longest, run)
		} else {
			run = 0
		}
	}
	fence := strings.Repeat("`", max(3, longest+1))
	fmt.Fprintf(b, "%stext\n%s%s\n\n", fence, text, fence)
}
