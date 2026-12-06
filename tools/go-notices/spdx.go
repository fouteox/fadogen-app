package main

import (
	"fmt"
	"strings"
	"unicode"
)

// satisfiable reports whether an SPDX license expression can be honored
// with accepted licenses only: an OR needs one accepted side and an AND
// both. `X WITH exception` is never satisfied, since the accepted list
// names no exception and an unreviewed one could add terms of its own.
func satisfiable(expression string, accepted map[string]bool) (bool, error) {
	tokens := spdxTokens(expression)
	if len(tokens) == 0 {
		return false, fmt.Errorf("empty license expression %q", expression)
	}
	parser := &spdxParser{tokens: tokens, accepted: accepted}
	ok, err := parser.or()
	if err != nil {
		return false, fmt.Errorf("license expression %q: %w", expression, err)
	}
	if parser.pos != len(tokens) {
		return false, fmt.Errorf("license expression %q: unexpected %q", expression, tokens[parser.pos])
	}
	return ok, nil
}

func spdxTokens(expression string) []string {
	var tokens []string
	var current strings.Builder
	flush := func() {
		if current.Len() > 0 {
			tokens = append(tokens, current.String())
			current.Reset()
		}
	}
	for _, r := range expression {
		switch {
		case r == '(' || r == ')':
			flush()
			tokens = append(tokens, string(r))
		case unicode.IsSpace(r):
			flush()
		default:
			current.WriteRune(r)
		}
	}
	flush()
	return tokens
}

type spdxParser struct {
	tokens   []string
	pos      int
	accepted map[string]bool
}

func (p *spdxParser) peek() string {
	if p.pos < len(p.tokens) {
		return p.tokens[p.pos]
	}
	return ""
}

func (p *spdxParser) or() (bool, error) {
	ok, err := p.and()
	if err != nil {
		return false, err
	}
	for strings.EqualFold(p.peek(), "OR") {
		p.pos++
		right, err := p.and()
		if err != nil {
			return false, err
		}
		ok = ok || right
	}
	return ok, nil
}

func (p *spdxParser) and() (bool, error) {
	ok, err := p.atom()
	if err != nil {
		return false, err
	}
	for strings.EqualFold(p.peek(), "AND") {
		p.pos++
		right, err := p.atom()
		if err != nil {
			return false, err
		}
		ok = ok && right
	}
	return ok, nil
}

func (p *spdxParser) atom() (bool, error) {
	token := p.peek()
	switch {
	case token == "":
		return false, fmt.Errorf("missing license")
	case token == "(":
		p.pos++
		ok, err := p.or()
		if err != nil {
			return false, err
		}
		if p.peek() != ")" {
			return false, fmt.Errorf("unbalanced parenthesis")
		}
		p.pos++
		return ok, nil
	case token == ")" || isSPDXOperator(token):
		return false, fmt.Errorf("unexpected %q", token)
	}
	p.pos++
	license := token
	if strings.EqualFold(p.peek(), "WITH") {
		p.pos++
		exception := p.peek()
		if exception == "" || exception == "(" || exception == ")" || isSPDXOperator(exception) {
			return false, fmt.Errorf("WITH names no exception")
		}
		p.pos++
		return false, nil
	}
	return p.accepted[license], nil
}

func isSPDXOperator(token string) bool {
	return strings.EqualFold(token, "AND") || strings.EqualFold(token, "OR") || strings.EqualFold(token, "WITH")
}
