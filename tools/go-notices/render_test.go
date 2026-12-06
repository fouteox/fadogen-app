package main

import (
	"strings"
	"testing"
)

func text(pkg *Package, path, content string, licenses ...string) Text {
	return Text{Package: pkg, File: File{Path: path, Content: []byte(content)}, Licenses: licenses, Notice: isNotice(path)}
}

func TestIdenticalTextsShareAGroupAndCopyrightLinesStayApart(t *testing.T) {
	apache := "Apache License\nVersion 2.0\n"
	a, b, c, d := goModule("a"), goModule("b"), goModule("c"), goModule("d")
	groups := groupTexts([]Text{
		text(a, "LICENSE", apache, "Apache-2.0"),
		text(b, "LICENSE", strings.ReplaceAll(apache, "\n", "\r\n")+"\r\n\r\n", "Apache-2.0"),
		text(c, "LICENSE", "MIT License\nCopyright (c) 2026 C\n", "MIT"),
		text(d, "LICENSE", "MIT License\nCopyright (c) 2026 D\n", "MIT"),
		text(a, "NOTICE", "A notice\n"),
	})
	if len(groups) != 4 {
		t.Fatalf("got %d groups, want 4", len(groups))
	}
	if groups[0].Heading() != "Apache-2.0" || len(groups[0].Entries) != 2 {
		t.Errorf("the Apache texts were not merged: %+v", groups[0])
	}
	if groups[1].Heading() != "MIT" || groups[2].Heading() != "MIT" || groups[1].Text == groups[2].Text {
		t.Error("MIT texts differing by their copyright line were merged")
	}
	if !groups[3].Notice || groups[3].Heading() != "Notice" {
		t.Errorf("the notice is not last: %+v", groups[3])
	}
}

func TestAnMPLGroupNeedsTheSourceOfEveryPackage(t *testing.T) {
	withSource := goModule("a")
	withoutSource := goModule("b")
	withoutSource.SourceURL = ""
	notice := &Notice{Title: "T", Name: "t", Stdlib: text(goModule("std"), "LICENSE", "BSD"), Groups: groupTexts([]Text{
		text(withSource, "LICENSE", "Mozilla Public License 2.0\n", "MPL-2.0"),
		text(withoutSource, "LICENSE", "Mozilla Public License 2.0\n", "MPL-2.0"),
	})}
	if _, err := notice.Render(); err == nil || !strings.Contains(err.Error(), "names no source archive") {
		t.Fatalf("want the missing source refused, got %v", err)
	}

	withoutSource.SourceURL = "https://proxy.golang.org/b/@v/v1.0.0.zip"
	rendered, err := notice.Render()
	if err != nil {
		t.Fatal(err)
	}
	if !strings.Contains(rendered, "- Go module `b` v1.0.0: `LICENSE`, source https://proxy.golang.org/b/@v/v1.0.0.zip") {
		t.Errorf("the source is not printed:\n%s", rendered)
	}
}

func TestADeclaredMPLPackageNeedsItsSource(t *testing.T) {
	pkg := &Package{Ecosystem: ecosystemNpm, Name: "ical.js", Version: "2.2.1", Declared: "MPL-2.0"}
	notice := &Notice{Title: "T", Name: "t", Stdlib: text(goModule("std"), "LICENSE", "BSD"), DeclaredOnly: []*Package{pkg}}
	if _, err := notice.Render(); err == nil {
		t.Fatal("rendered an MPL-2.0 package without its source")
	}
}

func TestReplacementsAreWrittenWithBothModules(t *testing.T) {
	pkg := goModule("github.com/chungthuang/quic-go")
	pkg.Version = "v0.45.1"
	pkg.Replaces = &ModuleVersion{Path: "github.com/quic-go/quic-go", Version: "v0.45.0"}
	want := "`github.com/quic-go/quic-go` v0.45.0 => `github.com/chungthuang/quic-go` v0.45.1"
	if got := pkg.Label(); got != want {
		t.Errorf("got %s, want %s", got, want)
	}
}

func TestAFenceOutlastsTheBackticksOfItsText(t *testing.T) {
	var b strings.Builder
	writeFenced(&b, "a ```` b\n")
	if !strings.HasPrefix(b.String(), "`````text\n") {
		t.Errorf("the fence can be closed by the text: %q", b.String())
	}
}

func TestCandidatesFollowTheGoLicensesPattern(t *testing.T) {
	for path, want := range map[string]bool{
		"LICENSE":                          true,
		"LICENSE.md":                       true,
		"licence.txt":                      true,
		"COPYING":                          true,
		"UNLICENSE":                        true,
		"NOTICE":                           true,
		"third_party/snappy/LICENSE":       true,
		"LICENSE-SQLITE":                   true,
		"README.md":                        false,
		"testdata/LICENSE":                 false,
		"internal/testdata/x/LICENSE":      false,
		"src/elements/License.mjs":         false,
		"license.go":                       false,
		"docs/MY_LICENSE":                  false,
		"vendor/github.com/x/y/LICENSE.go": false,
	} {
		if got := isCandidate(path); got != want {
			t.Errorf("isCandidate(%q) = %v, want %v", path, got, want)
		}
	}
}
