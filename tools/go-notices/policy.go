package main

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"os"
	"sort"
	"strings"
	"sync"

	"github.com/google/go-licenses/v2/licenses"
)

// identifier names the licenses a file carries.
type identifier interface {
	identify(content []byte) ([]string, error)
}

// goLicensesClassifier is the classifier `go-licenses report` uses, which
// reads files from disk: each candidate is written to a private temporary
// file first.
type goLicensesClassifier struct {
	mu         sync.Mutex
	classifier licenses.Classifier
}

func newGoLicensesClassifier() (*goLicensesClassifier, error) {
	classifier, err := licenses.NewClassifier()
	if err != nil {
		return nil, fmt.Errorf("loading the go-licenses classifier: %w", err)
	}
	return &goLicensesClassifier{classifier: classifier}, nil
}

func (g *goLicensesClassifier) identify(content []byte) ([]string, error) {
	g.mu.Lock()
	defer g.mu.Unlock()
	file, err := os.CreateTemp("", "go-notices-candidate-")
	if err != nil {
		return nil, err
	}
	defer func() { _ = os.Remove(file.Name()) }()
	if _, err := file.Write(content); err != nil {
		_ = file.Close()
		return nil, err
	}
	if err := file.Close(); err != nil {
		return nil, err
	}
	found, err := g.classifier.Identify(file.Name())
	if err != nil {
		return nil, err
	}
	names := make([]string, 0, len(found))
	for _, license := range found {
		names = append(names, license.Name)
	}
	sort.Strings(names)
	return names, nil
}

// policy holds the accepted licenses and the reviewed exceptions, and
// records which exceptions a run used.
type policy struct {
	accepted   map[string]bool
	mu         sync.Mutex
	exceptions map[string]*exceptionUse
}

type exceptionUse struct {
	Exception
	used bool
}

func (c *Config) policy() *policy {
	p := &policy{accepted: map[string]bool{}, exceptions: map[string]*exceptionUse{}}
	for _, license := range c.Accepted {
		p.accepted[license] = true
	}
	for _, exception := range c.Exceptions {
		p.exceptions[exception.key()] = &exceptionUse{Exception: exception}
	}
	return p
}

// unusedExceptions lists the exceptions no file matched, sorted.
func (p *policy) unusedExceptions() []Exception {
	p.mu.Lock()
	defer p.mu.Unlock()
	var unused []Exception
	for _, use := range p.exceptions {
		if !use.used {
			unused = append(unused, use.Exception)
		}
	}
	sort.Slice(unused, func(i, j int) bool { return unused[i].key() < unused[j].key() })
	return unused
}

// Text is a reviewed license or notice file, with the licenses it carries.
type Text struct {
	Package  *Package
	File     File
	Licenses []string
	Notice   bool
}

// Review is what the policy keeps of a set of packages.
type Review struct {
	Texts []Text
	// DeclaredOnly are the npm packages that ship no license file and
	// declare an accepted license in their package.json.
	DeclaredOnly []*Package
}

// review classifies every candidate file of the packages and applies the
// policy. A license file must be identified, by the classifier or by an
// exception, and carry accepted licenses only. A NOTICE file is kept
// verbatim whatever it says, but a license the classifier finds in it must
// be accepted too. A Go module must ship at least one license file; an npm
// package without one must declare an accepted license expression in its
// package.json, the only statement of its license it carries. Every
// violation is reported, not only the first.
func (p *policy) review(packages []*Package, id identifier) (*Review, error) {
	result := &Review{}
	var problems []error
	for _, pkg := range packages {
		licensed, refused := false, false
		for _, file := range pkg.Files {
			text, keep, err := p.reviewFile(pkg, file, id)
			if err != nil {
				problems = append(problems, err)
				refused = true
				continue
			}
			if !keep {
				continue
			}
			if !text.Notice {
				licensed = true
			}
			result.Texts = append(result.Texts, text)
		}
		// A package whose license file was refused is reported once, for
		// that file, rather than a second time as shipping none.
		if licensed || refused {
			continue
		}
		label := fmt.Sprintf("%s %s %s", pkg.Ecosystem, pkg.Name, pkg.Version)
		switch {
		case pkg.Ecosystem != ecosystemNpm:
			problems = append(problems, fmt.Errorf("%s ships no license file", label))
		case pkg.Declared == "":
			problems = append(problems, fmt.Errorf("%s ships no license file and its package.json declares no license", label))
		default:
			ok, err := satisfiable(pkg.Declared, p.accepted)
			if err != nil {
				problems = append(problems, fmt.Errorf("%s ships no license file: %w", label, err))
			} else if !ok {
				problems = append(problems, fmt.Errorf("%s ships no license file and declares %s, outside the accepted list", label, pkg.Declared))
			} else {
				result.DeclaredOnly = append(result.DeclaredOnly, pkg)
			}
		}
	}
	return result, errors.Join(problems...)
}

// reviewFile judges one file and says whether it is kept in the notice.
func (p *policy) reviewFile(pkg *Package, file File, id identifier) (Text, bool, error) {
	digest := sha256.Sum256(file.Content)
	sum := hex.EncodeToString(digest[:])
	label := fmt.Sprintf("%s %s %s: %s (sha256 %s)", pkg.Ecosystem, pkg.Name, pkg.Version, file.Path, sum)
	text := Text{Package: pkg, File: file, Notice: isNotice(file.Path)}

	if exception := p.exception(pkg, file.Path, sum); exception != nil {
		switch {
		case exception.Omit:
			return text, false, nil
		case exception.Notice:
			text.Notice = true
		default:
			text.Licenses = append([]string(nil), exception.Licenses...)
			sort.Strings(text.Licenses)
		}
		return text, true, nil
	}

	found, err := id.identify(file.Content)
	if err != nil {
		return text, false, fmt.Errorf("%s: %w", label, err)
	}
	text.Licenses = found
	if len(found) == 0 && !text.Notice {
		return text, false, fmt.Errorf("%s: the classifier identifies no license", label)
	}
	var refused []string
	for _, license := range found {
		if !p.accepted[license] {
			refused = append(refused, license)
		}
	}
	if len(refused) > 0 {
		return text, false, fmt.Errorf("%s: %s outside the accepted list", label, strings.Join(refused, ", "))
	}
	return text, true, nil
}

func (p *policy) exception(pkg *Package, path, sum string) *Exception {
	key := Exception{Ecosystem: pkg.Ecosystem, Package: pkg.Name, Path: path, SHA256: sum}.key()
	p.mu.Lock()
	defer p.mu.Unlock()
	use, ok := p.exceptions[key]
	if !ok {
		return nil
	}
	use.used = true
	return &use.Exception
}
