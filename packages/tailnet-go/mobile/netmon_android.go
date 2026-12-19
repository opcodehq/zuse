//go:build android

package zusetailnet

import (
	"encoding/json"
	"net"
	"sync"

	"tailscale.com/net/netmon"
)

type androidIface struct {
	Index    int      `json:"index"`
	Name     string   `json:"name"`
	MTU      int      `json:"mtu"`
	Up       bool     `json:"up"`
	Loopback bool     `json:"loopback"`
	Addrs    []string `json:"addrs"`
}

var (
	androidIfacesMu sync.RWMutex
	androidIfaces   []netmon.Interface
)

func init() {
	// Android 11+ (API 30+) denies netlink interface dumps from unprivileged apps,
	// causing Go's net.Interfaces() inside tsnet's netmon to fail. Serve the real
	// interface list pushed from Android's NetworkInterface API (with a fallback
	// active interface if none has been pushed yet so AnyInterfaceUp() is true).
	netmon.RegisterInterfaceGetter(func() ([]netmon.Interface, error) {
		androidIfacesMu.RLock()
		list := append([]netmon.Interface(nil), androidIfaces...)
		androidIfacesMu.RUnlock()
		if len(list) > 0 {
			return list, nil
		}
		_, ipNet, _ := net.ParseCIDR("192.0.2.1/24")
		return []netmon.Interface{
			{
				Interface: &net.Interface{
					Index: 1,
					MTU:   1500,
					Name:  "wlan0",
					Flags: net.FlagUp | net.FlagBroadcast | net.FlagMulticast,
				},
				AltAddrs: []net.Addr{ipNet},
			},
		}, nil
	})
}

func updateAndroidInterfaces(rawJSON string) {
	var parsed []androidIface
	if err := json.Unmarshal([]byte(rawJSON), &parsed); err != nil {
		return
	}
	out := make([]netmon.Interface, 0, len(parsed))
	for i, item := range parsed {
		var flags net.Flags
		if item.Up {
			flags |= net.FlagUp | net.FlagMulticast | net.FlagBroadcast
		}
		if item.Loopback {
			flags |= net.FlagLoopback
		}
		mtu := item.MTU
		if mtu <= 0 {
			mtu = 1500
		}
		idx := item.Index
		if idx <= 0 {
			idx = i + 1
		}
		addrs := make([]net.Addr, 0, len(item.Addrs))
		for _, a := range item.Addrs {
			if ip, ipNet, err := net.ParseCIDR(a); err == nil {
				// Preserve the interface's actual host IP rather than the masked network address.
				ipNet.IP = ip
				addrs = append(addrs, ipNet)
			} else if ip := net.ParseIP(a); ip != nil {
				mask := net.CIDRMask(32, 32)
				if ip.To4() == nil {
					mask = net.CIDRMask(128, 128)
				}
				addrs = append(addrs, &net.IPNet{IP: ip, Mask: mask})
			}
		}
		out = append(out, netmon.Interface{
			Interface: &net.Interface{
				Index: idx,
				MTU:   mtu,
				Name:  item.Name,
				Flags: flags,
			},
			AltAddrs: addrs,
		})
	}
	androidIfacesMu.Lock()
	androidIfaces = out
	androidIfacesMu.Unlock()
}
