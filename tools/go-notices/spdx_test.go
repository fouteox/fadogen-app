package main

import "testing"

func TestSatisfiableEvaluatesSPDXExpressions(t *testing.T) {
	accepted := map[string]bool{"MIT": true, "Apache-2.0": true, "MPL-2.0": true}
	for expression, want := range map[string]bool{
		"MIT":                                   true,
		"GPL-3.0":                               false,
		"MIT OR GPL-3.0":                        true,
		"(MPL-2.0 OR Apache-2.0)":               true,
		"MIT AND GPL-3.0":                       false,
		"MIT AND (Apache-2.0 OR GPL-3.0)":       true,
		"Apache-2.0 WITH LLVM-exception":        false,
		"MIT WITH Unknown-exception":            false,
		"MIT WITH Unknown-exception OR MPL-2.0": true,
		"GPL-2.0 WITH Classpath-exception-2.0":  false,
		"(MIT) or (GPL-3.0)":                    true,
	} {
		got, err := satisfiable(expression, accepted)
		if err != nil {
			t.Errorf("%q: %v", expression, err)
			continue
		}
		if got != want {
			t.Errorf("%q: got %v, want %v", expression, got, want)
		}
	}
	for _, malformed := range []string{"", "(MIT", "MIT OR", "MIT WITH", "SEE LICENSE IN LICENSE.txt", "AND MIT"} {
		if _, err := satisfiable(malformed, accepted); err == nil {
			t.Errorf("%q: parsed", malformed)
		}
	}
}
