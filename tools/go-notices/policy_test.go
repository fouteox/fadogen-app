package main

import (
	"crypto/sha256"
	"encoding/hex"
	"strings"
	"testing"
)

// fakeIdentifier answers from the content itself, so the policy is tested
// apart from the classifier.
type fakeIdentifier map[string][]string

func (f fakeIdentifier) identify(content []byte) ([]string, error) {
	return f[string(content)], nil
}

var classifierAnswers = fakeIdentifier{
	"mit text":      {"MIT"},
	"gpl text":      {"GPL-3.0"},
	"notice text":   nil,
	"apache notice": {"Apache-2.0"},
	"agpl notice":   {"AGPL-3.0"},
	"unknown text":  nil,
}

func goModule(name string, files ...File) *Package {
	return &Package{Ecosystem: ecosystemGo, Name: name, Version: "v1.0.0", SourceURL: "https://proxy.golang.org/" + name + "/@v/v1.0.0.zip", Files: files}
}

func sha(content string) string {
	digest := sha256.Sum256([]byte(content))
	return hex.EncodeToString(digest[:])
}

func TestTheAcceptedListDecides(t *testing.T) {
	cases := []struct {
		name    string
		pkg     *Package
		problem string
	}{
		{"an accepted license", goModule("a", File{"LICENSE", []byte("mit text")}), ""},
		{"a license outside the list", goModule("a", File{"LICENSE", []byte("gpl text")}), "GPL-3.0 outside the accepted list"},
		{"an unidentified license file", goModule("a", File{"LICENSE", []byte("unknown text")}, File{"COPYING", []byte("mit text")}), "identifies no license"},
		{"a notice beside a license", goModule("a", File{"LICENSE", []byte("mit text")}, File{"NOTICE", []byte("notice text")}), ""},
		{"a notice naming an accepted license", goModule("a", File{"LICENSE", []byte("mit text")}, File{"NOTICE.txt", []byte("apache notice")}), ""},
		{"a notice naming a refused license", goModule("a", File{"LICENSE", []byte("mit text")}, File{"NOTICE", []byte("agpl notice")}), "AGPL-3.0 outside"},
		{"a module without license file", goModule("a", File{"NOTICE", []byte("notice text")}), "ships no license file"},
		{"a module without any file", goModule("a"), "ships no license file"},
	}
	for _, c := range cases {
		t.Run(c.name, func(t *testing.T) {
			_, err := testPolicy().review([]*Package{c.pkg}, classifierAnswers)
			switch {
			case c.problem == "" && err != nil:
				t.Fatalf("refused: %v", err)
			case c.problem != "" && (err == nil || !strings.Contains(err.Error(), c.problem)):
				t.Fatalf("want %q, got %v", c.problem, err)
			}
		})
	}
}

func TestAnExceptionAnswersForItsExactFile(t *testing.T) {
	cfg := &Config{
		Accepted: []string{"MIT", "BlueOak-1.0.0"},
		Exceptions: []Exception{
			{Ecosystem: ecosystemGo, Package: "a", Path: "LICENSE", SHA256: sha("unknown text"), Licenses: []string{"BlueOak-1.0.0"}, Reason: "r"},
			{Ecosystem: ecosystemGo, Package: "a", Path: "assets/LICENSE", SHA256: sha("gpl text"), Omit: true, Reason: "r"},
			{Ecosystem: ecosystemGo, Package: "a", Path: "LICENSE-DATA", SHA256: sha("unknown text"), Notice: true, Reason: "r"},
		},
	}
	pkg := goModule("a",
		File{"LICENSE", []byte("unknown text")},
		File{"assets/LICENSE", []byte("gpl text")},
		File{"LICENSE-DATA", []byte("unknown text")},
	)
	p := cfg.policy()
	review, err := p.review([]*Package{pkg}, classifierAnswers)
	if err != nil {
		t.Fatal(err)
	}
	if len(review.Texts) != 2 {
		t.Fatalf("kept %d texts, want the license and the notice", len(review.Texts))
	}
	if got := review.Texts[0].Licenses; len(got) != 1 || got[0] != "BlueOak-1.0.0" {
		t.Errorf("licenses: %v", got)
	}
	if !review.Texts[1].Notice {
		t.Error("the notice exception kept a license")
	}
	if unused := p.unusedExceptions(); len(unused) != 0 {
		t.Errorf("unused: %v", unused)
	}

	// The same path with another content is a new file to review.
	changed := goModule("a", File{"LICENSE", []byte("unknown text, edited")})
	if _, err := cfg.policy().review([]*Package{changed}, classifierAnswers); err == nil {
		t.Fatal("the exception answered for changed content")
	}
	// Another package shipping the same content is not covered either.
	other := goModule("b", File{"LICENSE", []byte("unknown text")})
	if _, err := cfg.policy().review([]*Package{other}, classifierAnswers); err == nil {
		t.Fatal("the exception answered for another package")
	}
}

func TestAnNpmPackageWithoutLicenseFileFallsBackToItsDeclaration(t *testing.T) {
	npm := func(declared string) *Package {
		return &Package{Ecosystem: ecosystemNpm, Name: "p", Version: "1.0.0", SourceURL: "https://registry.npmjs.org/p/-/p-1.0.0.tgz", Declared: declared}
	}
	p := (&Config{Accepted: []string{"MIT", "Apache-2.0"}}).policy()

	review, err := p.review([]*Package{npm("(MIT OR GPL-3.0)")}, classifierAnswers)
	if err != nil || len(review.DeclaredOnly) != 1 {
		t.Fatalf("an accepted declaration was refused: %v", err)
	}
	for declared, problem := range map[string]string{
		"GPL-3.0":              "outside the accepted list",
		"MIT AND GPL-3.0":      "outside the accepted list",
		"":                     "declares no license",
		"SEE LICENSE IN x.txt": "license expression",
	} {
		_, err := p.review([]*Package{npm(declared)}, classifierAnswers)
		if err == nil || !strings.Contains(err.Error(), problem) {
			t.Errorf("%q: want %q, got %v", declared, problem, err)
		}
	}
}

func TestTheGoLicensesClassifierIdentifiesAnMITText(t *testing.T) {
	classifier, err := newGoLicensesClassifier()
	if err != nil {
		t.Fatal(err)
	}
	names, err := classifier.identify([]byte(readTestdata(t, "modules/fixturelib/LICENSE")))
	if err != nil {
		t.Fatal(err)
	}
	if len(names) != 1 || names[0] != "MIT" {
		t.Fatalf("got %v", names)
	}
}
