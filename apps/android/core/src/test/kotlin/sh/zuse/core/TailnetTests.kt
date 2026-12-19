package sh.zuse.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue
import kotlinx.serialization.json.Json
import okhttp3.OkHttpClient

class TailnetTests {
    @Test
    fun classifiesTailnetHosts() {
        assertTrue(TailnetRouting.isTailnetHost("100.64.0.1"))
        assertTrue(TailnetRouting.isTailnetHost("100.127.255.254"))
        assertTrue(TailnetRouting.isTailnetHost("my-mac.tail1234.ts.net"))
        assertTrue(TailnetRouting.isTailnetHost("fd7a:115c:a1e0::1"))
        assertTrue(TailnetRouting.isTailnetHost("[fd7a:115c:a1e0::1]"))

        assertFalse(TailnetRouting.isTailnetHost("192.168.1.20"))
        assertFalse(TailnetRouting.isTailnetHost("100.63.0.1"))
        assertFalse(TailnetRouting.isTailnetHost("100.128.0.1"))
        assertFalse(TailnetRouting.isTailnetHost("example.com"))
    }

    @Test
    fun routesWsViaForwarderAndWssViaHttpConnectProxy() {
        val base = OkHttpClient()
        try {
            TailnetRouting.activeProxy =
                TailnetProxy.fromStatus(
                    TailnetStatus(
                        state = "running",
                        proxyAddr = "127.0.0.1:41234",
                        proxyUser = "user",
                        proxyPass = "pass",
                    )
                )
            TailnetRouting.forwarder = { target ->
                assertEquals("100.100.1.2:27657", target)
                51234
            }
            assertNotNull(TailnetRouting.activeProxy)

            // Plain ws:// rewrites to loopback forwarder (OkHttp only CONNECTs TLS).
            val (wsUrl, wsClient) =
                TailnetRouting.resolve("ws://100.100.1.2:27657/api/paired-rpc/x", base)
            assertEquals("ws://127.0.0.1:51234/api/paired-rpc/x", wsUrl)
            assertSame(base, wsClient)

            // Secure wss:// keeps original host (preserving SNI) and uses HTTP CONNECT proxy.
            val (wssUrl, wssClient) =
                TailnetRouting.resolve("wss://box.tail1.ts.net:27658/api/paired-rpc/x", base)
            assertEquals("wss://box.tail1.ts.net:27658/api/paired-rpc/x", wssUrl)
            assertNotNull(wssClient.proxy)
            assertEquals(
                41234,
                (wssClient.proxy!!.address() as java.net.InetSocketAddress).port,
            )

            // Non-tailnet routes bypass embedded tsnet completely.
            val (lanUrl, lanClient) =
                TailnetRouting.resolve("ws://192.168.1.20:27657/api/paired-rpc/x", base)
            assertEquals("ws://192.168.1.20:27657/api/paired-rpc/x", lanUrl)
            assertSame(base, lanClient)
            assertNull(lanClient.proxy)
        } finally {
            TailnetRouting.activeProxy = null
            TailnetRouting.forwarder = null
        }
    }

    @Test
    fun decodesPreLoginStatusWithEmptyIps() {
        val json = Json { ignoreUnknownKeys = true; coerceInputValues = true }
        val status =
            json.decodeFromString<TailnetStatus>(
                """{"state":"needs_login","authUrl":"https://login.tailscale.com/a/abc","ips":[]}"""
            )
        assertTrue(status.needsLogin)
        assertEquals("https://login.tailscale.com/a/abc", status.authUrl)
        assertTrue(status.ips.isEmpty())
        assertNull(TailnetProxy.fromStatus(status))
    }
}
