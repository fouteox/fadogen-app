package main

import (
	"context"
	"errors"
	"io"
	"net/http"
	"strings"
	"testing"
)

func TestGetRefusesAnotherHostOrScheme(t *testing.T) {
	fetcher := memoryFetcher(map[string]string{"https://example.com/x": "x", "http://raw.githubusercontent.com/x": "x"})
	for _, url := range []string{"https://example.com/x", "http://raw.githubusercontent.com/x", "https://user@raw.githubusercontent.com/x"} {
		if _, err := fetcher.get(context.Background(), url, githubRawHost); err == nil {
			t.Errorf("%s: fetched", url)
		}
	}
}

// flakyTransport fails with a server error a given number of times first.
type flakyTransport struct {
	failures int
	calls    int
	status   int
}

func (f *flakyTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	f.calls++
	status := http.StatusOK
	if f.calls <= f.failures {
		status = f.status
	}
	return &http.Response{StatusCode: status, Status: http.StatusText(status), Body: io.NopCloser(strings.NewReader("body")), Request: req, Header: http.Header{}}, nil
}

func TestGetRetriesAServerErrorButNotANotFound(t *testing.T) {
	transient := &flakyTransport{failures: 2, status: http.StatusBadGateway}
	fetcher := newHTTPFetcher(transient)
	fetcher.retryDelay = 0
	body, err := fetcher.get(context.Background(), "https://"+githubRawHost+"/x", githubRawHost)
	if err != nil || string(body) != "body" || transient.calls != 3 {
		t.Fatalf("got %q, %v after %d calls", body, err, transient.calls)
	}

	missing := &flakyTransport{failures: 3, status: http.StatusNotFound}
	fetcher = newHTTPFetcher(missing)
	fetcher.retryDelay = 0
	if _, err := fetcher.get(context.Background(), "https://"+githubRawHost+"/x", githubRawHost); err == nil || missing.calls != 1 {
		t.Fatalf("a 404 was retried or accepted: %v after %d calls", err, missing.calls)
	}
}

// redirectTransport redirects every request to another host.
type redirectTransport struct{}

func (redirectTransport) RoundTrip(req *http.Request) (*http.Response, error) {
	if req.URL.Host != githubRawHost {
		return nil, errors.New("followed the redirect")
	}
	header := http.Header{}
	header.Set("Location", "https://example.com/x")
	return &http.Response{StatusCode: http.StatusFound, Status: "302 Found", Body: io.NopCloser(strings.NewReader("")), Request: req, Header: header}, nil
}

func TestGetRefusesARedirectToAnotherHost(t *testing.T) {
	fetcher := newHTTPFetcher(redirectTransport{})
	fetcher.retryDelay = 0
	_, err := fetcher.get(context.Background(), "https://"+githubRawHost+"/x", githubRawHost)
	if err == nil || !strings.Contains(err.Error(), "refusing the redirect") {
		t.Fatalf("want the redirect refused, got %v", err)
	}
}

func TestProductionGoEnvDropsWhatCouldDisableTheChecks(t *testing.T) {
	base := []string{"PATH=/bin", "GOFLAGS=-insecure", "GONOSUMDB=*", "GOPROXY=https://mirror.example", "GOSUMDB=off", "goprivate=*", "HOME=/home/x"}
	env := goEnv(base, map[string]string{"GOPROXY": goProxy, "GOSUMDB": sumDB, "GOENV": "off"})
	got := strings.Join(env, " ")
	for _, banned := range []string{"-insecure", "GONOSUMDB=*", "mirror.example", "GOSUMDB=off", "goprivate"} {
		if strings.Contains(got, banned) {
			t.Errorf("%q survived: %s", banned, got)
		}
	}
	for _, kept := range []string{"PATH=/bin", "HOME=/home/x", "GOPROXY=" + goProxy, "GOSUMDB=" + sumDB, "GOENV=off"} {
		if !strings.Contains(got, kept) {
			t.Errorf("%q is missing: %s", kept, got)
		}
	}
	production := strings.Join(productionGoEnv(), " ")
	for _, required := range []string{"GOPROXY=" + goProxy, "GOSUMDB=" + sumDB, "GOENV=off", "GOFLAGS= ", "GONOSUMDB= ", "GOINSECURE= "} {
		if !strings.Contains(production+" ", required) {
			t.Errorf("the production environment lacks %q", required)
		}
	}
}
