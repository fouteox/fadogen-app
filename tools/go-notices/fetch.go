package main

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"time"
)

// maxDownloadSize bounds every HTTP download: the largest is an npm
// tarball, and none comes close.
const maxDownloadSize = 64 << 20

// httpFetcher downloads over HTTPS from an explicit host only, and never
// follows a redirect to another host.
type httpFetcher struct {
	client *http.Client
	// retryDelay is the wait before the second attempt, doubled before the
	// third.
	retryDelay time.Duration
}

// newHTTPFetcher returns a fetcher on the given transport, the default one
// when nil. Tests pass a transport that answers from memory.
func newHTTPFetcher(transport http.RoundTripper) *httpFetcher {
	client := &http.Client{
		Transport: transport,
		Timeout:   2 * time.Minute,
		CheckRedirect: func(req *http.Request, via []*http.Request) error {
			if req.URL.Scheme != "https" || req.URL.Host != via[0].URL.Host {
				return fmt.Errorf("refusing the redirect from %s to %s", via[0].URL, req.URL)
			}
			if len(via) >= 5 {
				return errors.New("too many redirects")
			}
			return nil
		},
	}
	return &httpFetcher{client: client, retryDelay: 2 * time.Second}
}

// get downloads rawURL, which must be an https URL on host.
func (f *httpFetcher) get(ctx context.Context, rawURL, host string) ([]byte, error) {
	parsed, err := url.Parse(rawURL)
	if err != nil {
		return nil, err
	}
	if parsed.Scheme != "https" || parsed.Host != host || parsed.User != nil {
		return nil, fmt.Errorf("%s is not an https URL on %s", rawURL, host)
	}

	var lastErr error
	delay := f.retryDelay
	for attempt := 1; attempt <= 3; attempt++ {
		body, retry, err := f.getOnce(ctx, rawURL)
		if err == nil {
			return body, nil
		}
		lastErr = err
		if !retry || attempt == 3 {
			break
		}
		select {
		case <-ctx.Done():
			return nil, ctx.Err()
		case <-time.After(delay):
		}
		delay *= 2
	}
	return nil, lastErr
}

// getOnce performs one attempt and says whether a failure is worth another:
// a network error or a server-side status, never a 404.
func (f *httpFetcher) getOnce(ctx context.Context, rawURL string) ([]byte, bool, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, false, err
	}
	resp, err := f.client.Do(req)
	if err != nil {
		return nil, true, err
	}
	defer func() { _ = resp.Body.Close() }()
	if resp.StatusCode != http.StatusOK {
		retry := resp.StatusCode >= 500 || resp.StatusCode == http.StatusTooManyRequests
		return nil, retry, fmt.Errorf("GET %s: %s", rawURL, resp.Status)
	}
	body, err := io.ReadAll(io.LimitReader(resp.Body, maxDownloadSize+1))
	if err != nil {
		return nil, true, fmt.Errorf("GET %s: %w", rawURL, err)
	}
	if len(body) > maxDownloadSize {
		return nil, false, fmt.Errorf("GET %s: larger than %d bytes", rawURL, maxDownloadSize)
	}
	return body, false, nil
}
