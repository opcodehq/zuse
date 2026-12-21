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

// NetworkChanged notifies the embedded node of a network path change or
// foreground resume so it rebinds sockets promptly.
func (n *Node) NetworkChanged() {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl != nil {
		impl.NetworkChanged()
	}
}

// LastDialError returns the most recent forwarder dial error, if any.
func (n *Node) LastDialError() string {
	n.mu.Lock()
	impl := n.impl
	n.mu.Unlock()
	if impl == nil {
		return ""
	}
	return impl.LastDialError()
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
