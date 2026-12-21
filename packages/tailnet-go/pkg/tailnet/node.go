package tailnet

import (
	"bufio"
	"context"
	"crypto/rand"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"tailscale.com/tsnet"
)

// Config configures an embedded userspace Tailscale node.
type Config struct {
	StateDir   string `json:"stateDir"`
	Hostname   string `json:"hostname"`
	AuthKey    string `json:"authKey,omitempty"`
	ControlURL string `json:"controlUrl,omitempty"`
	Ephemeral  bool   `json:"ephemeral,omitempty"`
}

// Status is a non-blocking JSON-serializable snapshot of the embedded node.
type Status struct {
	State       string   `json:"state"`
	AuthURL     string   `json:"authUrl,omitempty"`
	DNSName     string   `json:"dnsName,omitempty"`
	IPs         []string `json:"ips"`
	LoginName   string   `json:"loginName,omitempty"`
	TailnetName string   `json:"tailnetName,omitempty"`
	UserID      uint64   `json:"userId,omitempty"`
	Tagged      bool     `json:"tagged,omitempty"`
	ProxyAddr   string   `json:"proxyAddr,omitempty"`
	ProxyUser   string   `json:"proxyUser,omitempty"`
	ProxyPass   string   `json:"proxyPass,omitempty"`
	TCPPort     uint16   `json:"tcpPort,omitempty"`
	HTTPSPort   uint16   `json:"httpsPort,omitempty"`
	Error       string   `json:"error,omitempty"`
}

// Node owns an in-process tsnet.Server, an authenticated loopback HTTP CONNECT
// proxy for client-side dialing, per-target loopback TCP forwarders (for
// mobile URLSession / simple sockets), and optional host-side TCP/HTTPS
// listeners that forward incoming tailnet traffic to a local loopback port.
type Node struct {
	mu           sync.RWMutex
	server       *tsnet.Server
	ctx          context.Context
	cancel       context.CancelFunc
	exposeCancel context.CancelFunc
	status       Status
	pollErr      string
	exposeErr    string
	lastDialErr  string
	proxyLn      net.Listener
	proxyAuthHdr string
	forwards     map[string]*forwarder
	exposed      []net.Listener
	closed       bool
}

type forwarder struct {
	ln   net.Listener
	port int
}

func randomHex(n int) (string, error) {
	b := make([]byte, n)
	if _, err := rand.Read(b); err != nil {
		return "", err
	}
	return hex.EncodeToString(b), nil
}

// Start boots an embedded tsnet node and its authenticated loopback proxy.
func Start(cfg Config) (*Node, error) {
	if strings.TrimSpace(cfg.StateDir) == "" {
		return nil, errors.New("stateDir is required")
	}
	if err := os.MkdirAll(cfg.StateDir, 0o700); err != nil {
		return nil, fmt.Errorf("create state dir: %w", err)
	}
	hostname := strings.TrimSpace(cfg.Hostname)
	if hostname == "" {
		if h, err := os.Hostname(); err == nil && strings.TrimSpace(h) != "" {
			hostname = "zuse-" + sanitizeHostname(h)
		} else {
			hostname = "zuse-device"
		}
	}

	user, err := randomHex(12)
	if err != nil {
		return nil, err
	}
	pass, err := randomHex(24)
	if err != nil {
		return nil, err
	}

	s := &tsnet.Server{
		Dir:        filepath.Clean(cfg.StateDir),
		Hostname:   hostname,
		AuthKey:    cfg.AuthKey,
		ControlURL: cfg.ControlURL,
		Ephemeral:  cfg.Ephemeral,
		Logf:       func(string, ...any) {},
	}
	if err := s.Start(); err != nil {
		return nil, fmt.Errorf("start tsnet: %w", err)
	}

	proxyLn, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		_ = s.Close()
		return nil, fmt.Errorf("listen loopback proxy: %w", err)
	}

	ctx, cancel := context.WithCancel(context.Background())
	basic := "Basic " + base64.StdEncoding.EncodeToString([]byte(user+":"+pass))
	n := &Node{
		server:       s,
		ctx:          ctx,
		cancel:       cancel,
		proxyLn:      proxyLn,
		proxyAuthHdr: basic,
		forwards:     make(map[string]*forwarder),
		status: Status{
			State:     "starting",
			IPs:       []string{},
			ProxyAddr: proxyLn.Addr().String(),
			ProxyUser: user,
			ProxyPass: pass,
		},
	}

	go n.serveProxy(proxyLn)
	go n.pollStatus()

	return n, nil
}

func sanitizeHostname(raw string) string {
	raw = strings.ToLower(strings.TrimSpace(raw))
	var b strings.Builder
	for _, r := range raw {
		if (r >= 'a' && r <= 'z') || (r >= '0' && r <= '9') || r == '-' {
			b.WriteRune(r)
		} else if r == '.' || r == '_' || r == ' ' {
			b.WriteRune('-')
		}
		if b.Len() >= 48 {
			break
		}
	}
	out := strings.Trim(b.String(), "-")
	if out == "" {
		return "device"
	}
	return out
}

// Status returns a copy of the latest status snapshot.
func (n *Node) Status() Status {
	n.mu.RLock()
	defer n.mu.RUnlock()
	cp := n.status
	cp.IPs = make([]string, len(n.status.IPs))
	copy(cp.IPs, n.status.IPs)
	if n.exposeErr != "" {
		cp.Error = n.exposeErr
	} else {
		cp.Error = n.pollErr
	}
	return cp
}

// StatusJSON returns the JSON-encoded status snapshot.
func (n *Node) StatusJSON() string {
	b, _ := json.Marshal(n.Status())
	return string(b)
}

func (n *Node) pollStatus() {
	ticker := time.NewTicker(1 * time.Second)
	defer ticker.Stop()
	for {
		n.refreshOnce()
		select {
		case <-n.ctx.Done():
			return
		case <-ticker.C:
		}
	}
}

func (n *Node) refreshOnce() {
	lc, err := n.server.LocalClient()
	if err != nil {
		return
	}
	ctx, cancel := context.WithTimeout(n.ctx, 3*time.Second)
	defer cancel()
	st, err := lc.Status(ctx)
	if err != nil {
		n.mu.Lock()
		if !n.closed {
			n.pollErr = err.Error()
		}
		n.mu.Unlock()
		return
	}

	var ips []string
	for _, ip := range st.TailscaleIPs {
		ips = append(ips, ip.String())
	}
	if ips == nil {
		ips = []string{}
	}

	var dnsName, loginName, tailnetName string
	var userID uint64
	var tagged bool
	if st.Self != nil {
		dnsName = strings.TrimSuffix(st.Self.DNSName, ".")
		userID = uint64(st.Self.UserID)
		tagged = st.Self.Tags != nil && st.Self.Tags.Len() > 0
		if profile, ok := st.User[st.Self.UserID]; ok {
			loginName = profile.LoginName
			if loginName == "tagged-devices" {
				tagged = true
			}
		}
	}
	if st.CurrentTailnet != nil {
		tailnetName = st.CurrentTailnet.Name
	}

	state := "starting"
	switch st.BackendState {
	case "Running":
		state = "running"
	case "NeedsLogin":
		state = "needs_login"
	case "NeedsMachineAuth":
		state = "needs_approval"
	case "Stopped", "NoState":
		state = "stopped"
	default:
		state = strings.ToLower(st.BackendState)
	}

	n.mu.Lock()
	if !n.closed {
		n.status.State = state
		n.status.AuthURL = st.AuthURL
		n.status.DNSName = dnsName
		n.status.IPs = ips
		n.status.LoginName = loginName
		n.status.TailnetName = tailnetName
		n.status.UserID = userID
		n.status.Tagged = tagged
		if state == "running" || state == "needs_login" || state == "needs_approval" {
			n.pollErr = ""
		}
	}
	n.mu.Unlock()
}

// Dial opens a TCP connection to a peer on the tailnet.
func (n *Node) Dial(ctx context.Context, network, addr string) (net.Conn, error) {
	return n.server.Dial(ctx, network, addr)
}

// PeerInfo is a summary of an online peer on the tailnet, for discovery.
type PeerInfo struct {
	HostName string   `json:"hostName"`
	DNSName  string   `json:"dnsName,omitempty"`
	OS       string   `json:"os,omitempty"`
	IPs      []string `json:"ips"`
}

// PeersJSON returns a JSON array of online peers on this tailnet.
func (n *Node) PeersJSON() (string, error) {
	lc, err := n.server.LocalClient()
	if err != nil {
		return "", err
	}
	ctx, cancel := context.WithTimeout(n.ctx, 3*time.Second)
	defer cancel()
	st, err := lc.Status(ctx)
	if err != nil {
		return "", err
	}
	peers := make([]PeerInfo, 0, len(st.Peer))
	for _, p := range st.Peer {
		if p == nil || !p.Online {
			continue
		}
		ips := make([]string, 0, len(p.TailscaleIPs))
		for _, ip := range p.TailscaleIPs {
			ips = append(ips, ip.String())
		}
		peers = append(peers, PeerInfo{
			HostName: p.HostName,
			DNSName:  strings.TrimSuffix(p.DNSName, "."),
			OS:       p.OS,
			IPs:      ips,
		})
	}
	b, err := json.Marshal(peers)
	if err != nil {
		return "", err
	}
	return string(b), nil
}

// WhoIsJSON queries Tailscale's LocalClient WhoIs for a tailnet peer IP/addr
// and returns the JSON-encoded WhoIsResponse.
func (n *Node) WhoIsJSON(addr string) (string, error) {
	lc, err := n.server.LocalClient()
	if err != nil {
		return "", err
	}
	ctx, cancel := context.WithTimeout(n.ctx, 3*time.Second)
	defer cancel()
	who, err := lc.WhoIs(ctx, addr)
	if err != nil {
		return "", err
	}
	b, err := json.Marshal(who)
	if err != nil {
		return "", err
	}
	return string(b), nil
}

// Forward returns a loopback 127.0.0.1 port that forwards TCP connections to
// targetAddr over the embedded tailnet. Repeated calls for the same targetAddr
// reuse the same loopback listener until Stop() is called.
func (n *Node) Forward(targetAddr string) (int, error) {
	targetAddr = strings.TrimSpace(targetAddr)
	if _, _, err := net.SplitHostPort(targetAddr); err != nil {
		return 0, fmt.Errorf("invalid target address %q: %w", targetAddr, err)
	}

	n.mu.Lock()
	if n.closed {
		n.mu.Unlock()
		return 0, errors.New("tailnet node is stopped")
	}
	if existing, ok := n.forwards[targetAddr]; ok {
		port := existing.port
		n.mu.Unlock()
		return port, nil
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		n.mu.Unlock()
		return 0, err
	}
	port := ln.Addr().(*net.TCPAddr).Port
	fw := &forwarder{ln: ln, port: port}
	n.forwards[targetAddr] = fw
	n.mu.Unlock()

	go func() {
		defer func() {
			_ = ln.Close()
			n.mu.Lock()
			if n.forwards[targetAddr] == fw {
				delete(n.forwards, targetAddr)
			}
			n.mu.Unlock()
		}()
		for {
			client, err := ln.Accept()
			if err != nil {
				return
			}
			go n.pipeToTailnet(client, targetAddr)
		}
	}()
	return port, nil
}

// NetworkChanged notifies tsnet's netmon to re-check interfaces and rebind
// sockets after Wi-Fi/cellular switches or mobile foreground resume.
func (n *Node) NetworkChanged() {
	n.mu.RLock()
	closed := n.closed
	srv := n.server
	n.mu.RUnlock()
	if closed || srv == nil {
		return
	}
	if sys := srv.Sys(); sys != nil {
		if nm, ok := sys.NetMon.GetOK(); ok && nm != nil {
			nm.InjectEvent()
		}
	}
}

// LastDialError returns the most recent error from a loopback forwarder dial,
// cleared when a subsequent dial succeeds.
func (n *Node) LastDialError() string {
	n.mu.RLock()
	defer n.mu.RUnlock()
	return n.lastDialErr
}

func (n *Node) pipeToTailnet(client net.Conn, targetAddr string) {
	defer client.Close()
	dialCtx, cancel := context.WithTimeout(n.ctx, 15*time.Second)
	upstream, err := n.server.Dial(dialCtx, "tcp", targetAddr)
	cancel()
	if err != nil {
		n.mu.Lock()
		if !n.closed {
			n.lastDialErr = err.Error()
		}
		n.mu.Unlock()
		return
	}
	n.mu.Lock()
	if !n.closed {
		n.lastDialErr = ""
	}
	n.mu.Unlock()
	defer upstream.Close()
	splice(client, upstream)
}

// ExposeTCP asynchronously listens on tailnetPort once the node is up and
// forwards accepted connections to localTarget (e.g. "127.0.0.1:27657").
// Never blocks waiting for login.
func (n *Node) ExposeTCP(tailnetPort uint16, localTarget string) error {
	return n.ExposeTCPWithPeerHeader(tailnetPort, localTarget, "")
}

// ExposeTCPWithPeerHeader is like ExposeTCP, and when headerToken is non-empty
// writes a single authenticated preamble line (`ZUSE-PEER <token> <remoteAddr>\n`)
// to localTarget before splicing so the local listener knows the real tailnet peer IP.
func (n *Node) ExposeTCPWithPeerHeader(tailnetPort uint16, localTarget string, headerToken string) error {
	n.mu.Lock()
	if n.closed {
		n.mu.Unlock()
		return errors.New("tailnet node is stopped")
	}
	if n.exposeCancel == nil {
		_, cancel := context.WithCancel(n.ctx)
		n.exposeCancel = cancel
	}
	ctx, cancel := context.WithCancel(n.ctx)
	prevCancel := n.exposeCancel
	n.exposeCancel = func() {
		cancel()
		if prevCancel != nil {
			prevCancel()
		}
	}
	n.mu.Unlock()

	go func() {
		if _, err := n.server.Up(ctx); err != nil {
			return
		}
		if ctx.Err() != nil {
			return
		}
		ln, err := n.server.Listen("tcp", fmt.Sprintf(":%d", tailnetPort))
		if err != nil {
			n.mu.Lock()
			if !n.closed && ctx.Err() == nil {
				n.exposeErr = fmt.Sprintf("tsnet listen tcp :%d: %v", tailnetPort, err)
			}
			n.mu.Unlock()
			return
		}
		n.mu.Lock()
		if n.closed || ctx.Err() != nil {
			n.mu.Unlock()
			_ = ln.Close()
			return
		}
		n.exposed = append(n.exposed, ln)
		n.status.TCPPort = tailnetPort
		n.exposeErr = ""
		n.mu.Unlock()
		n.acceptForwardLoop(ln, localTarget, headerToken)
	}()
	return nil
}

// ExposeHTTPS asynchronously listens with automatic Tailscale TLS certificates
// on tailnetPort once the node is up, and forwards decrypted connections to
// localTarget (e.g. "127.0.0.1:27658"). Never blocks waiting for login.
func (n *Node) ExposeHTTPS(tailnetPort uint16, localTarget string) error {
	n.mu.Lock()
	if n.closed {
		n.mu.Unlock()
		return errors.New("tailnet node is stopped")
	}
	ctx, cancel := context.WithCancel(n.ctx)
	prevCancel := n.exposeCancel
	n.exposeCancel = func() {
		cancel()
		if prevCancel != nil {
			prevCancel()
		}
	}
	n.mu.Unlock()

	go func() {
		if _, err := n.server.Up(ctx); err != nil {
			return
		}
		if ctx.Err() != nil {
			return
		}
		ln, err := n.server.ListenTLS("tcp", fmt.Sprintf(":%d", tailnetPort))
		if err != nil {
			n.mu.Lock()
			if !n.closed && ctx.Err() == nil {
				n.exposeErr = fmt.Sprintf("tsnet listen tls :%d: %v", tailnetPort, err)
			}
			n.mu.Unlock()
			return
		}
		n.mu.Lock()
		if n.closed || ctx.Err() != nil {
			n.mu.Unlock()
			_ = ln.Close()
			return
		}
		n.exposed = append(n.exposed, ln)
		n.status.HTTPSPort = tailnetPort
		n.exposeErr = ""
		n.mu.Unlock()
		n.acceptForwardLoop(ln, localTarget, "")
	}()
	return nil
}

// StopExpose closes all active host-side listeners and cancels pending ones
// without stopping the node.
func (n *Node) StopExpose() {
	n.mu.Lock()
	cancelExpose := n.exposeCancel
	n.exposeCancel = nil
	if cancelExpose != nil {
		// Cancel while holding n.mu so no in-flight expose goroutine can pass
		// ctx.Err() == nil and register a listener after StopExpose returns.
		cancelExpose()
	}
	listeners := n.exposed
	n.exposed = nil
	n.status.TCPPort = 0
	n.status.HTTPSPort = 0
	n.exposeErr = ""
	n.mu.Unlock()
	for _, ln := range listeners {
		_ = ln.Close()
	}
}

func (n *Node) acceptForwardLoop(ln net.Listener, localTarget string, headerToken string) {
	for {
		peer, err := ln.Accept()
		if err != nil {
			return
		}
		go func(c net.Conn) {
			defer c.Close()
			local, err := net.DialTimeout("tcp", localTarget, 5*time.Second)
			if err != nil {
				return
			}
			defer local.Close()
			if headerToken != "" {
				remote := ""
				if addr := c.RemoteAddr(); addr != nil {
					remote = addr.String()
				}
				if _, err := io.WriteString(local, "ZUSE-PEER "+headerToken+" "+remote+"\n"); err != nil {
					return
				}
			}
			splice(c, local)
		}(peer)
	}
}

// serveProxy runs a minimal authenticated HTTP CONNECT proxy bound to 127.0.0.1.
func (n *Node) serveProxy(ln net.Listener) {
	for {
		conn, err := ln.Accept()
		if err != nil {
			return
		}
		go n.handleProxyConn(conn)
	}
}

func (n *Node) handleProxyConn(conn net.Conn) {
	defer conn.Close()
	_ = conn.SetReadDeadline(time.Now().Add(10 * time.Second))
	br := bufio.NewReader(conn)
	req, err := http.ReadRequest(br)
	if err != nil {
		return
	}
	_ = conn.SetReadDeadline(time.Time{})

	if req.Method != http.MethodConnect {
		_, _ = io.WriteString(conn, "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\n\r\n")
		return
	}
	gotAuth := req.Header.Get("Proxy-Authorization")
	if subtle.ConstantTimeCompare([]byte(gotAuth), []byte(n.proxyAuthHdr)) != 1 {
		_, _ = io.WriteString(conn, "HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"zuse-tailnet\"\r\nContent-Length: 0\r\n\r\n")
		return
	}

	target := req.Host
	if _, _, err := net.SplitHostPort(target); err != nil {
		_, _ = io.WriteString(conn, "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
		return
	}

	dialCtx, cancel := context.WithTimeout(n.ctx, 15*time.Second)
	upstream, err := n.server.Dial(dialCtx, "tcp", target)
	cancel()
	if err != nil {
		_, _ = io.WriteString(conn, "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
		return
	}
	defer upstream.Close()

	if _, err := io.WriteString(conn, "HTTP/1.1 200 Connection Established\r\n\r\n"); err != nil {
		return
	}
	if buffered := br.Buffered(); buffered > 0 {
		if _, err := io.CopyN(upstream, br, int64(buffered)); err != nil {
			return
		}
	}
	splice(conn, upstream)
}

func splice(a, b net.Conn) {
	done := make(chan struct{}, 2)
	cp := func(dst, src net.Conn) {
		_, _ = io.Copy(dst, src)
		done <- struct{}{}
	}
	go cp(a, b)
	go cp(b, a)
	<-done
	// Unblock the other direction promptly so half-dead peers cannot leak goroutines.
	_ = a.SetDeadline(time.Now())
	_ = b.SetDeadline(time.Now())
	<-done
}

// Logout signs this embedded node out of the tailnet and stops it.
func (n *Node) Logout() error {
	lc, err := n.server.LocalClient()
	if err == nil {
		ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		err = lc.Logout(ctx)
		cancel()
	}
	_ = n.Stop()
	return err
}

// Stop shuts down listeners, proxy, forwarders, and the tsnet.Server.
func (n *Node) Stop() error {
	n.mu.Lock()
	if n.closed {
		n.mu.Unlock()
		return nil
	}
	n.closed = true
	n.status.State = "stopped"
	n.status.AuthURL = ""
	n.status.ProxyAddr = ""
	n.status.TCPPort = 0
	n.status.HTTPSPort = 0
	cancelExpose := n.exposeCancel
	n.exposeCancel = nil
	listeners := n.exposed
	n.exposed = nil
	forwards := n.forwards
	n.forwards = nil
	proxyLn := n.proxyLn
	n.proxyLn = nil
	n.mu.Unlock()

	if cancelExpose != nil {
		cancelExpose()
	}
	n.cancel()
	if proxyLn != nil {
		_ = proxyLn.Close()
	}
	for _, ln := range listeners {
		_ = ln.Close()
	}
	for _, fw := range forwards {
		_ = fw.ln.Close()
	}
	return n.server.Close()
}
