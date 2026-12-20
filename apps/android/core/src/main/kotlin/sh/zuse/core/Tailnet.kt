package sh.zuse.core

import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Proxy
import java.net.URI
import kotlinx.serialization.Serializable
import okhttp3.Credentials
import okhttp3.OkHttpClient

/** Snapshot returned by Zuse's embedded Go `tsnet` node (`StatusJSON`). */
@Serializable
data class TailnetStatus(
    val state: String = "stopped",
    val authUrl: String? = null,
    val dnsName: String? = null,
    val ips: List<String> = emptyList(),
    val loginName: String? = null,
    val tailnetName: String? = null,
    val proxyAddr: String? = null,
    val proxyUser: String? = null,
    val proxyPass: String? = null,
    val error: String? = null,
) {
    val isRunning: Boolean
        get() = state == "running"

    val needsLogin: Boolean
        get() = state == "needs_login"
}

/** Loopback HTTP CONNECT proxy owned by the embedded `tsnet` node. */
data class TailnetProxy(
    val host: String,
    val port: Int,
    val user: String,
    val pass: String,
) {
    companion object {
        fun fromStatus(status: TailnetStatus): TailnetProxy? {
            if (!status.isRunning) return null
            val addr = status.proxyAddr?.takeIf { it.isNotBlank() } ?: return null
            val user = status.proxyUser?.takeIf { it.isNotBlank() } ?: return null
            val pass = status.proxyPass?.takeIf { it.isNotBlank() } ?: return null
            val idx = addr.lastIndexOf(':')
            if (idx <= 0 || idx == addr.length - 1) return null
            val host = addr.substring(0, idx).removePrefix("[").removeSuffix("]")
            val port = addr.substring(idx + 1).toIntOrNull() ?: return null
            if (port !in 1..65535) return null
            return TailnetProxy(host, port, user, pass)
        }
    }
}

/**
 * Routes tailnet WebSocket dials through Zuse's embedded `tsnet` node when
 * active, leaving LAN, relay, and system-VPN traffic untouched:
 * - `ws://` uses a loopback TCP forwarder (`Node.forward`) because OkHttp only
 *   sends HTTP CONNECT for TLS (`wss://`) destinations.
 * - `wss://` uses the authenticated HTTP CONNECT proxy so TLS SNI is preserved.
 */
object TailnetRouting {
    @Volatile var activeProxy: TailnetProxy? = null
    @Volatile var forwarder: ((String) -> Int?)? = null

    private data class CachedProxyClient(
        val base: OkHttpClient,
        val proxy: TailnetProxy,
        val client: OkHttpClient,
    )

    @Volatile private var cachedProxy: CachedProxyClient? = null

    fun isTailnetHost(rawHost: String): Boolean {
        val host = rawHost.trim().removePrefix("[").removeSuffix("]").lowercase()
        if (host.endsWith(".ts.net")) return true
        val parts = host.split('.')
        if (parts.size == 4) {
            val octets = parts.map { it.toIntOrNull() ?: return false }
            if (octets.all { it in 0..255 }) {
                return octets[0] == 100 && octets[1] in 64..127
            }
        }
        if (host.contains(':')) {
            val bytes =
                try {
                    InetAddress.getByName(host).address
                } catch (_: Throwable) {
                    return false
                }
            if (bytes.size == 16) {
                val a = ((bytes[0].toInt() and 0xff) shl 8) or (bytes[1].toInt() and 0xff)
                val b = ((bytes[2].toInt() and 0xff) shl 8) or (bytes[3].toInt() and 0xff)
                val c = ((bytes[4].toInt() and 0xff) shl 8) or (bytes[5].toInt() and 0xff)
                return a == 0xfd7a && b == 0x115c && c == 0xa1e0
            }
        }
        return false
    }

    fun resolve(
        url: String,
        base: OkHttpClient,
        includeShortNames: Boolean = false,
    ): Pair<String, OkHttpClient> {
        val uri =
            try {
                URI(url)
            } catch (_: Throwable) {
                return url to base
            }
        val host = uri.host ?: return url to base
        val isShortName = includeShortNames && !host.contains('.') && !host.contains(':')
        if (!isTailnetHost(host) && !isShortName) return url to base

        if (uri.scheme.equals("ws", ignoreCase = true) || uri.scheme.equals("http", ignoreCase = true)) {
            val fwd = forwarder ?: return url to base
            val port = if (uri.port > 0) uri.port else 80
            val bareHost = host.removePrefix("[").removeSuffix("]")
            val target = if (bareHost.contains(':')) "[$bareHost]:$port" else "$bareHost:$port"
            val localPort = fwd(target)?.takeIf { it in 1..65535 } ?: return url to base
            val rewritten =
                URI(
                    uri.scheme,
                    uri.userInfo,
                    "127.0.0.1",
                    localPort,
                    uri.path,
                    uri.query,
                    uri.fragment,
                ).toString()
            return rewritten to base
        }

        if (uri.scheme.equals("wss", ignoreCase = true) || uri.scheme.equals("https", ignoreCase = true)) {
            return url to proxyClientFor(base)
        }

        return url to base
    }

    private fun proxyClientFor(base: OkHttpClient): OkHttpClient {
        val proxy = activeProxy ?: return base
        cachedProxy?.takeIf { it.base === base && it.proxy == proxy }?.let { return it.client }
        val auth = Credentials.basic(proxy.user, proxy.pass)
        val built =
            base
                .newBuilder()
                .proxy(Proxy(Proxy.Type.HTTP, InetSocketAddress(proxy.host, proxy.port)))
                .proxyAuthenticator { _, response ->
                    if (response.request.header("Proxy-Authorization") != null) {
                        null
                    } else {
                        response.request
                            .newBuilder()
                            .header("Proxy-Authorization", auth)
                            .build()
                    }
                }
                .build()
        cachedProxy = CachedProxyClient(base, proxy, built)
        return built
    }
}
