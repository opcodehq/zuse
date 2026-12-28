// Package zusetailnet exposes gomobile-compatible bindings for Zuse's embedded
// userspace Tailscale node (Android .aar and iOS/macOS .xcframework).
package zusetailnet

import (
	"errors"
	"sync"

	"sh.zuse/tailnet/pkg/tailnet"
)

// Node wraps an embedded tsnet.Server for mobile clients.
type Node struct {
	mu   sync.Mutex
	impl *tailnet.Node
}

// NewNode allocates a stopped Node wrapper.
func NewNode() *Node {
	return &Node{}
}

// SetAndroidInterfaces pushes the host's Java NetworkInterface snapshot into
// tsnet's netmon on Android 11+ (no-op on other platforms).
func SetAndroidInterfaces(interfacesJSON string) {
	updateAndroidInterfaces(interfacesJSON)
}

// Start boots the embedded Tailscale node with state stored in stateDir.
func (n *Node) Start(stateDir, hostname, authKey string) error {
	n.mu.Lock()
	defer n.mu.Unlock()
	if n.impl != nil {
		return nil
	}
	impl, err := tailnet.Start(tailnet.Config{
		StateDir: stateDir,
		Hostname: hostname,
		AuthKey:  authKey,
	})
	if err != nil {
		return err
	}
	n.impl = impl
	return nil
}

// StatusJSON returns a JSON snapshot of the node's state, login URL, IPs,
// DNS name, and loopback proxy credentials.
func (n *Node) StatusJSON() string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return `{"state":"stopped","ips":[]}`
	}
	return impl.StatusJSON()
}

// ProxyAddr returns the loopback HTTP CONNECT proxy address ("127.0.0.1:port").
func (n *Node) ProxyAddr() string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return ""
	}
	return impl.Status().ProxyAddr
}

// ProxyUser returns the per-session HTTP CONNECT proxy username.
func (n *Node) ProxyUser() string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return ""
	}
	return impl.Status().ProxyUser
}

// ProxyPass returns the per-session HTTP CONNECT proxy password.
func (n *Node) ProxyPass() string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return ""
	}
	return impl.Status().ProxyPass
}

// Forward opens (or reuses) a local loopback TCP forwarder to targetAddr over
// the embedded tailnet and returns the local port.
func (n *Node) Forward(targetAddr string) (int, error) {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return 0, errors.New("tailnet node is not started")
	}
	return impl.Forward(targetAddr)
}

// Wake repairs the node's sockets if the app was suspended, and reports whether
// it was. Call it on returning to the foreground, before dialing.
func (n *Node) Wake() bool {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return false
	}
	return impl.Wake()
}

// SetDefaultInterface records the interface the OS routes through ("en0",
// "pdp_ip0"). Apple's cellular default route has no gateway, so tsnet cannot
// find it alone and would never rebind after leaving Wi-Fi. It applies
// process-wide and may be called before Start. No-op on other platforms.
func SetDefaultInterface(name string) {
	updateDefaultInterface(name)
}

// NetworkChanged has the node look at the network again after a path change.
func (n *Node) NetworkChanged() {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl != nil {
		impl.NetworkChanged()
	}
}

// LastDialError returns why the most recent forwarded connection to targetAddr
// failed, or nothing if it worked.
func (n *Node) LastDialError(targetAddr string) string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return ""
	}
	return impl.LastDialError(targetAddr)
}

// Logout signs out of Tailscale and stops the embedded node.
func (n *Node) Logout() error {
	n.mu.Lock()
	impl := n.impl
	n.impl = nil
	n.mu.Unlock()
	if impl == nil {
		return nil
	}
	return impl.Logout()
}

// Stop shuts down the embedded node while keeping saved login state on disk.
func (n *Node) Stop() error {
	n.mu.Lock()
	impl := n.impl
	n.impl = nil
	n.mu.Unlock()
	if impl == nil {
		return nil
	}
	return impl.Stop()
}
