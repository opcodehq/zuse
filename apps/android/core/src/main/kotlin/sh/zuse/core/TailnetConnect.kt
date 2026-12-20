package sh.zuse.core

import java.io.IOException
import java.net.URI
import java.net.URLEncoder
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody

/**
 * Connect by name: ask a computer on the same tailnet to let this device pair, without a QR code.
 * The computer shows a confirmation code and, once allowed, hands back a regular invitation link.
 * Plain HTTP is fine here because tailnet traffic is already encrypted, and the computer refuses
 * these requests from outside its tailnet.
 */
object TailnetConnect {
    const val DEFAULT_PORT = 27657
    const val POLL_INTERVAL_MS = 2_000L
    const val POLL_TIMEOUT_MS = 300_000L

    data class HostInfo(val service: String?, val name: String?, val deviceId: String?, val requests: Boolean?)

    data class PairRequest(
        val id: String,
        val secret: String,
        /** The code both screens show, such as `123 456`. */
        val code: String,
        /** Present when the computer allowed the request straight away. */
        val link: String?,
    )

    sealed interface Status {
        data object Pending : Status

        data class Approved(val link: String) : Status

        data object Denied : Status

        data object Expired : Status
    }

    /** The computer could not be reached at all, as opposed to answering with an error. */
    class Unreachable(message: String) : ClientException(message)

    const val INVALID_ADDRESS =
        "Enter the computer’s Tailscale name, like my-mac or my-mac.tail1234.ts.net, or its 100.x address."
    const val EXPIRED = "The request timed out before the computer allowed it. Try again."

    /**
     * Turns what someone typed (`my-mac`, `my-mac.tail1234.ts.net`, `100.101.102.103:27657`,
     * `https://my-mac`) into the computer's base URL, like `http://my-mac:27657`. Only tailnet and
     * private addresses pass.
     */
    fun baseUrl(input: String): String {
        var text = input.trim().lowercase()
        val separator = text.indexOf("://")
        if (separator >= 0) {
            val scheme = text.substring(0, separator)
            if (scheme != "http" && scheme != "https") throw ClientException(INVALID_ADDRESS)
            text = text.substring(separator + 3)
        }
        text = text.trimEnd('/')
        // A bare IPv6 address has several colons and no brackets.
        if (text.count { it == ':' } > 1 && !text.startsWith("[")) text = "[$text]"
        if (text.isEmpty() || text.any { it.isWhitespace() || it in "/?#@" })
            throw ClientException(INVALID_ADDRESS)
        val uri = runCatching { URI("http://$text") }.getOrNull() ?: throw ClientException(INVALID_ADDRESS)
        val raw = uri.host ?: throw ClientException(INVALID_ADDRESS)
        if (raw.isEmpty() || uri.rawUserInfo != null) throw ClientException(INVALID_ADDRESS)
        // `URI` takes `host:port` with an out-of-range port as a registry authority with no host.
        val port = if (uri.port == -1) DEFAULT_PORT else uri.port
        if (port !in 1..65535) throw ClientException(INVALID_ADDRESS)
        val host = ComputerRoute.bare(raw)
        if (!isAllowedHost(host)) throw ClientException(INVALID_ADDRESS)
        val shown = if (host.contains(':')) "[$host]" else host
        return "http://$shown:$port"
    }

    /** A MagicDNS short name, a `*.ts.net` name, or a tailnet or private address. */
    fun isAllowedHost(host: String): Boolean {
        if (host.contains(':')) return Invitation.isTailnetHost(host) || Endpoint.isPrivateHost(host)
        val labels = host.split('.')
        val wellFormed =
            labels.all { label ->
                label.isNotEmpty() &&
                    label.length <= 63 &&
                    !label.startsWith("-") &&
                    !label.endsWith("-") &&
                    label.all { it in 'a'..'z' || it in '0'..'9' || it == '-' }
            }
        if (!wellFormed) return false
        val ipv4 = labels.size == 4 && labels.all { it.toIntOrNull()?.let { n -> n in 0..255 } == true }
        if (ipv4) return Endpoint.isPrivateHost(host)
        // Partial addresses like `100.101.102` are neither a name nor an address.
        if (labels.all { it.all(Char::isDigit) }) return false
        return labels.size == 1 || host.endsWith(".ts.net") || Endpoint.isPrivateHost(host)
    }

    // Requests

    private val http: OkHttpClient by lazy {
        OkHttpClient.Builder()
            .connectTimeout(4, TimeUnit.SECONDS)
            .callTimeout(10, TimeUnit.SECONDS)
            .followRedirects(false)
            .followSslRedirects(false)
            .build()
    }

    /** Confirms the address is a Zuse computer that takes connection requests. */
    suspend fun hostInfo(base: String): HostInfo {
        val (status, body) = send(Request.Builder().url("$base/.well-known/zuse/host").build(), base)
        return decodeHost(body, status, host(base))
    }

    /** Asks the computer to let this device connect. */
    suspend fun request(base: String, name: String, platform: String): PairRequest {
        val payload = obj("name" to name.json(), "platform" to platform.json()).toString()
        val (status, body) =
            send(
                Request.Builder()
                    .url("$base/api/pair-requests")
                    .post(payload.toRequestBody("application/json".toMediaType()))
                    .build(),
                base,
            )
        return decodeRequest(body, status)
    }

    /** Where a request stands. The link comes back only once. */
    suspend fun status(base: String, pending: PairRequest): Status {
        val path = URLEncoder.encode(pending.id, "UTF-8").replace("+", "%20")
        val (status, body) =
            send(
                Request.Builder()
                    .url("$base/api/pair-requests/$path")
                    .header("Authorization", "Bearer ${pending.secret}")
                    .build(),
                base,
            )
        return decodeStatus(body, status)
    }

    /**
     * Polls until the computer allows or declines the request, or it times out. Brief network
     * drops while waiting are retried.
     */
    suspend fun waitForLink(
        base: String,
        request: PairRequest,
        intervalMs: Long = POLL_INTERVAL_MS,
        timeoutMs: Long = POLL_TIMEOUT_MS,
    ): String {
        request.link?.let {
            return it
        }
        val deadline = System.nanoTime() + timeoutMs * 1_000_000
        while (System.nanoTime() < deadline) {
            delay(intervalMs)
            val current =
                try {
                    status(base, request)
                } catch (_: Unreachable) {
                    continue
                }
            when (current) {
                Status.Pending -> continue
                is Status.Approved -> return current.link
                Status.Denied -> throw ClientException("The computer declined this request.")
                Status.Expired -> throw ClientException(EXPIRED)
            }
        }
        throw ClientException(EXPIRED)
    }

    // Decoding

    fun decodeHost(body: String, status: Int, host: String?): HostInfo {
        val json = runCatching { WireJson.parseToJsonElement(body) }.getOrNull()
        val info =
            json?.let { HostInfo(it.text("service"), it.text("name"), it.text("deviceId"), (it.field("requests") as? JsonPrimitive)?.booleanOrNull) }
        if (status != 200 || info?.service != "zuse")
            throw ClientException("${host ?: "That address"} isn’t running a current version of Zuse.")
        if (info.requests == false)
            throw ClientException(
                "${info.name ?: host ?: "The computer"} isn’t taking connection requests. In Zuse on it, turn on Tailscale under Remote access."
            )
        return info
    }

    fun decodeRequest(body: String, status: Int): PairRequest {
        val json = runCatching { WireJson.parseToJsonElement(body) }.getOrNull()
        if (status !in 200..299 || json == null) throw ClientException(failureMessage(json, status))
        val id = json.text("id")?.takeIf { it.isNotEmpty() }
        val secret = json.text("secret")?.takeIf { it.isNotEmpty() }
        if (id == null || secret == null) throw ClientException("The computer sent an invalid response.")
        val link = if (json.text("status") == "approved") json.text("link") else null
        return PairRequest(id, secret, json.text("code").orEmpty(), link)
    }

    fun decodeStatus(body: String, status: Int): Status {
        if (status == 404) return Status.Expired
        val json = runCatching { WireJson.parseToJsonElement(body) }.getOrNull()
        if (status != 200 || json == null) throw ClientException(failureMessage(json, status))
        return when (json.text("status")) {
            "pending" -> Status.Pending
            "approved" ->
                Status.Approved(
                    json.text("link")?.takeIf { it.isNotEmpty() }
                        ?: throw ClientException("The computer allowed this request but sent no link. Try again.")
                )
            "denied" -> Status.Denied
            "expired" -> Status.Expired
            else -> throw ClientException("The computer sent an invalid response.")
        }
    }

    fun failureMessage(body: JsonElement?, status: Int): String {
        body?.text("error")?.takeIf { it.isNotEmpty() }?.let {
            return it
        }
        return when (status) {
            403 -> "The computer only takes requests over Tailscale."
            429 -> "Too many requests are waiting on the computer. Try again in a minute."
            else -> "The computer couldn’t take the request ($status)."
        }
    }

    private fun host(base: String): String? = runCatching { URI(base).host }.getOrNull()

    private suspend fun send(request: Request, base: String): Pair<Int, String> =
        withContext(Dispatchers.IO) {
            try {
                val (resolvedUrl, client) =
                    TailnetRouting.resolve(request.url.toString(), http, includeShortNames = true)
                val routed =
                    if (resolvedUrl == request.url.toString()) request
                    else request.newBuilder().url(resolvedUrl).build()
                client.newCall(routed).execute().use { it.code to it.body?.string().orEmpty() }
            } catch (_: IOException) {
                throw Unreachable(
                    "Couldn’t reach ${host(base) ?: "the computer"}. Check that Tailscale is on for both devices and Zuse is running on the computer."
                )
            }
        }
}
