// Command go-notices writes the third-party notices of the Go programs that
// Fadogen bundles: Caddy, Mailpit and cloudflared.
//
// Each of them is a statically linked Go binary, so the code of every module
// it links travels inside it. The command reads the build information the Go
// linker embeds in the binary that scripts/setup-binaries.ts placed in
// src-tauri/resources, downloads every linked module through the Go module
// proxy, verifies each download against the sum recorded in the binary,
// classifies its license and notice files with the go-licenses classifier,
// and writes licenses/<component>/THIRD_PARTY.md. A component that embeds a
// JavaScript bundle, Mailpit's web interface, also gets the license files of
// every production package of the lockfile at the revision it was built from.
//
// Run it from this directory:
//
//	go run . -root ../..
//
// Any download that does not match, any license the classifier cannot
// identify or that the accepted list of config.json leaves out, and any
// module without a license file fails the run.
package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"os"
	"os/signal"
	"path/filepath"
)

func main() {
	root := flag.String("root", "../..", "root of the fadogen-app repository")
	out := flag.String("out", "", "directory that receives <component>/THIRD_PARTY.md, src-tauri/resources/licenses by default")
	flag.Parse()

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt)
	defer stop()

	if err := run(ctx, *root, *out); err != nil {
		fmt.Fprintf(os.Stderr, "go-notices: %v\n", err)
		os.Exit(1)
	}
}

func run(ctx context.Context, root, out string) error {
	cfg, err := loadEmbeddedConfig()
	if err != nil {
		return err
	}
	pins, err := readPins(filepath.Join(root, "bundled-versions.json"))
	if err != nil {
		return err
	}
	resources := filepath.Join(root, "src-tauri", "resources")
	if out == "" {
		out = filepath.Join(resources, "licenses")
	}

	classifier, err := newGoLicensesClassifier()
	if err != nil {
		return err
	}
	workDir, err := os.MkdirTemp("", "go-notices-")
	if err != nil {
		return err
	}
	defer func() { _ = os.RemoveAll(workDir) }()

	env := &environment{
		modules:    &goModuleFetcher{env: productionGoEnv(), dir: workDir},
		http:       newHTTPFetcher(nil),
		classifier: classifier,
		policy:     cfg.policy(),
	}

	var failures []error
	for _, component := range cfg.Components {
		binary, err := component.locateBinary(resources)
		if err != nil {
			failures = append(failures, err)
			continue
		}
		notice, err := env.describe(ctx, component, binary, pins)
		if err != nil {
			failures = append(failures, fmt.Errorf("%s: %w", component.Title, err))
			continue
		}
		target := filepath.Join(out, component.Name, "THIRD_PARTY.md")
		if err := writeNotice(target, notice); err != nil {
			failures = append(failures, err)
			continue
		}
		fmt.Printf("%s %s: %d Go modules, %d npm packages, %d texts -> %s\n",
			component.Title, notice.Version, notice.GoModuleCount, notice.NpmPackageCount, len(notice.Groups), target)
	}
	for _, unused := range env.policy.unusedExceptions() {
		fmt.Fprintf(os.Stderr, "go-notices: warning: the exception for %s %s matched no file\n",
			unused.Package, unused.Path)
	}
	return errors.Join(failures...)
}

func writeNotice(target string, notice *Notice) error {
	text, err := notice.Render()
	if err != nil {
		return fmt.Errorf("%s: %w", target, err)
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		return err
	}
	return os.WriteFile(target, []byte(text), 0o644)
}
