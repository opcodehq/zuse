package main

/*
#include <stdint.h>
#include <stdlib.h>
*/
import "C"

import (
	"encoding/json"
	"sync"
	"sync/atomic"
	"unsafe"

	"sh.zuse/tailnet/pkg/tailnet"
)

var (
	nextHandle atomic.Uint64
	nodesMu    sync.RWMutex
	nodes      = map[uint64]*tailnet.Node{}
)

func setErr(errOut **C.char, err error) {
	if errOut != nil && err != nil {
		*errOut = C.CString(err.Error())
	}
}

func getNode(handle uint64) *tailnet.Node {
	nodesMu.RLock()
	defer nodesMu.RUnlock()
	return nodes[handle]
}

//export zuse_tailnet_start
func zuse_tailnet_start(configJSON *C.char, errOut **C.char) C.uint64_t {
	if configJSON == nil {
		setErr(errOut, errMsg("config JSON is null"))
		return 0
	}
	var cfg tailnet.Config
	if err := json.Unmarshal([]byte(C.GoString(configJSON)), &cfg); err != nil {
		setErr(errOut, err)
		return 0
	}
	node, err := tailnet.Start(cfg)
	if err != nil {
		setErr(errOut, err)
		return 0
	}
	id := nextHandle.Add(1)
	nodesMu.Lock()
	nodes[id] = node
	nodesMu.Unlock()
	return C.uint64_t(id)
}

//export zuse_tailnet_status
func zuse_tailnet_status(handle C.uint64_t) *C.char {
	node := getNode(uint64(handle))
	if node == nil {
		return C.CString(`{"state":"stopped","ips":[]}`)
	}
	return C.CString(node.StatusJSON())
}

//export zuse_tailnet_expose_tcp
func zuse_tailnet_expose_tcp(handle C.uint64_t, tailnetPort C.uint16_t, localTarget *C.char, errOut **C.char) C.int {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return -1
	}
	if err := node.ExposeTCP(uint16(tailnetPort), C.GoString(localTarget)); err != nil {
		setErr(errOut, err)
		return -1
	}
	return 0
}

//export zuse_tailnet_expose_tcp_with_header
func zuse_tailnet_expose_tcp_with_header(handle C.uint64_t, tailnetPort C.uint16_t, localTarget *C.char, headerToken *C.char, errOut **C.char) C.int {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return -1
	}
	token := ""
	if headerToken != nil {
		token = C.GoString(headerToken)
	}
	if err := node.ExposeTCPWithPeerHeader(uint16(tailnetPort), C.GoString(localTarget), token); err != nil {
		setErr(errOut, err)
		return -1
	}
	return 0
}

//export zuse_tailnet_expose_https
func zuse_tailnet_expose_https(handle C.uint64_t, tailnetPort C.uint16_t, localTarget *C.char, errOut **C.char) C.int {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return -1
	}
	if err := node.ExposeHTTPS(uint16(tailnetPort), C.GoString(localTarget)); err != nil {
		setErr(errOut, err)
		return -1
	}
	return 0
}

//export zuse_tailnet_stop_expose
func zuse_tailnet_stop_expose(handle C.uint64_t) {
	if node := getNode(uint64(handle)); node != nil {
		node.StopExpose()
	}
}

//export zuse_tailnet_forward
func zuse_tailnet_forward(handle C.uint64_t, targetAddr *C.char, errOut **C.char) C.int {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return -1
	}
	port, err := node.Forward(C.GoString(targetAddr))
	if err != nil {
		setErr(errOut, err)
		return -1
	}
	return C.int(port)
}

//export zuse_tailnet_peers
func zuse_tailnet_peers(handle C.uint64_t, errOut **C.char) *C.char {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return nil
	}
	raw, err := node.PeersJSON()
	if err != nil {
		setErr(errOut, err)
		return nil
	}
	return C.CString(raw)
}

//export zuse_tailnet_whois
func zuse_tailnet_whois(handle C.uint64_t, addr *C.char, errOut **C.char) *C.char {
	node := getNode(uint64(handle))
	if node == nil {
		setErr(errOut, errMsg("tailnet node not found"))
		return nil
	}
	raw, err := node.WhoIsJSON(C.GoString(addr))
	if err != nil {
		setErr(errOut, err)
		return nil
	}
	return C.CString(raw)
}

//export zuse_tailnet_logout
func zuse_tailnet_logout(handle C.uint64_t, errOut **C.char) C.int {
	nodesMu.Lock()
	node := nodes[uint64(handle)]
	delete(nodes, uint64(handle))
	nodesMu.Unlock()
	if node == nil {
		return 0
	}
	if err := node.Logout(); err != nil {
		setErr(errOut, err)
		return -1
	}
	return 0
}

//export zuse_tailnet_stop
func zuse_tailnet_stop(handle C.uint64_t) {
	nodesMu.Lock()
	node := nodes[uint64(handle)]
	delete(nodes, uint64(handle))
	nodesMu.Unlock()
	if node != nil {
		_ = node.Stop()
	}
}

//export zuse_tailnet_free_string
func zuse_tailnet_free_string(s *C.char) {
	if s != nil {
		C.free(unsafe.Pointer(s))
	}
}

type errMsg string

func (e errMsg) Error() string { return string(e) }

func main() {}
