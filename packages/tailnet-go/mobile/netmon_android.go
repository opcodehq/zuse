//go:build android

package zusetailnet

import (
	"tailscale.com/net/netmon"
)

func init() {
	// Android 11+ (API 30+) denies netlink interface dumps from unprivileged apps,
	// causing Go's net.Interfaces() inside tsnet's netmon to fail. Register a safe
	// getter so tsnet boots cleanly in userspace without VpnService.
	netmon.RegisterInterfaceGetter(func() ([]netmon.Interface, error) {
		return nil, nil
	})
}
