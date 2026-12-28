package tailnet

import (
	"bufio"
	"context"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	"tailscale.com/tsnet"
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

func loopbackNode(t *testing.T) *Node {
	t.Helper()
	ctx, cancel := context.WithCancel(context.Background())
	n := &Node{
		server:       &tsnet.Server{},
		ctx:          ctx,
		cancel:       cancel,
		proxyAuthHdr: "Basic test",
		forwards:     map[string]*forwarder{},
		dialErrs:     map[string]string{},
		lastAlive:    wallNow(),
		status:       Status{ProxyAddr: "127.0.0.1:0"},
	}
	n.ensureProxy()
	t.Cleanup(func() {
		cancel()
		n.mu.Lock()
		defer n.mu.Unlock()
		n.closed = true
		if n.proxyLn != nil {
			_ = n.proxyLn.Close()
		}
	})
	return n
}

func proxyAnswers(t *testing.T, n *Node) {
	t.Helper()
	conn, err := net.DialTimeout("tcp", n.Status().ProxyAddr, time.Second)
	if err != nil {
		t.Fatalf("proxy is not listening: %v", err)
	}
	defer conn.Close()
	_ = conn.SetDeadline(time.Now().Add(time.Second))
	_, _ = conn.Write([]byte("GET / HTTP/1.1\r\nHost: x\r\n\r\n"))
	line, _ := bufio.NewReader(conn).ReadString('\n')
	if !strings.Contains(line, "405") {
		t.Fatalf("proxy answered %q", line)
	}
}

func TestWakeOnlyRepairsAfterSuspension(t *testing.T) {
	n := loopbackNode(t)
	addr := n.Status().ProxyAddr
	port, err := n.Forward("100.64.0.1:27657")
	if err != nil {
		t.Fatal(err)
	}
	if n.Wake() {
		t.Fatal("a running node was treated as suspended")
	}
	if again, _ := n.Forward("100.64.0.1:27657"); again != port {
		t.Fatal("a running node lost its forwarder")
	}

	n.lastAlive = wallNow().Add(-time.Minute)
	if !n.Wake() {
		t.Fatal("suspension went unnoticed")
	}
	if n.Wake() {
		t.Fatal("one suspension was repaired twice")
	}
	if got := n.Status().ProxyAddr; got != addr {
		t.Fatalf("proxy moved from %s to %s", addr, got)
	}
	proxyAnswers(t, n)
	n.mu.RLock()
	left := len(n.forwards)
	n.mu.RUnlock()
	if left != 0 {
		t.Fatal("a possibly dead forwarder was kept")
	}
	if _, err := n.Forward("100.64.0.1:27657"); err != nil {
		t.Fatal(err)
	}
}

func TestLostProxyComesBack(t *testing.T) {
	n := loopbackNode(t)
	n.mu.RLock()
	ln := n.proxyLn
	n.mu.RUnlock()
	_ = ln.Close()
	deadline := time.Now().Add(2 * time.Second)
	for {
		n.mu.RLock()
		gone := n.proxyLn == nil
		n.mu.RUnlock()
		if gone {
			break
		}
		if time.Now().After(deadline) {
			t.Fatal("the lost listener was not noticed")
		}
		time.Sleep(5 * time.Millisecond)
	}
	n.ensureProxy()
	proxyAnswers(t, n)
}

// A real node with no sign-in: it must report that promptly and survive a wake.
func TestWakeOnLiveNode(t *testing.T) {
	control := httptest.NewServer(http.NotFoundHandler())
	defer control.Close()
	n, err := Start(Config{StateDir: t.TempDir(), Hostname: "zuse-test", ControlURL: control.URL})
	if err != nil {
		t.Fatal(err)
	}
	defer n.Stop()
	n.wakeMu.Lock()
	n.lastAlive = wallNow().Add(-time.Minute)
	n.wakeMu.Unlock()
	started := time.Now()
	n.Wake()
	if took := time.Since(started); took > time.Second {
		t.Fatalf("wake took %v", took)
	}
	proxyAnswers(t, n)
}
