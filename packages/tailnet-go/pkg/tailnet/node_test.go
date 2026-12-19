package tailnet

import (
	"strings"
	"testing"
)

func TestSanitizeHostname(t *testing.T) {
	cases := map[string]string{
		"My MacBook Pro.local": "my-macbook-pro-local",
		"  dev_box 01  ":       "dev-box-01",
		"!!!":                  "device",
	}
	for input, want := range cases {
		if got := sanitizeHostname(input); got != want {
			t.Fatalf("sanitizeHostname(%q) = %q, want %q", input, got, want)
		}
	}
}

func TestStatusJSONNeverEmitsNullIPs(t *testing.T) {
	n := &Node{
		status: Status{
			State:   "needs_login",
			AuthURL: "https://login.tailscale.com/a/test",
			IPs:     []string{},
		},
	}
	raw := n.StatusJSON()
	if strings.Contains(raw, `"ips":null`) {
		t.Fatalf("StatusJSON emitted null ips: %s", raw)
	}
	if !strings.Contains(raw, `"ips":[]`) {
		t.Fatalf("StatusJSON missing empty ips array: %s", raw)
	}
}
