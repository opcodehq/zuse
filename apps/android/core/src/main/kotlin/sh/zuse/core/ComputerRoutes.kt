package sh.zuse.core

import java.net.URI
import kotlinx.serialization.Serializable

/** One address a computer answers at. Holds no secrets. */
@Serializable
data class ComputerRoute(
    val kind: RouteClass,
    /** The host alone, such as `192.168.1.5`. */
    val address: String,
    /** False once it stopped answering on the network this device is on now. */
    val answers: Boolean = true,
) {
    /** As kept between launches, when nothing is known about what answers. */
    val remembered: ComputerRoute
        get() = copy(answers = true)

    companion object {
        /** A route as the paired link reports it: its kind and origin, like `http://10.0.0.2:27657`. */
        fun from(kind: String?, origin: String?, answers: Boolean): ComputerRoute? {
            val route = RouteClass.from(kind, null) ?: return null
            val host = origin?.let { runCatching { URI(it).host }.getOrNull() } ?: return null
            if (host.isEmpty()) return null
            return ComputerRoute(route, bare(host), answers)
        }

        fun bare(value: String): String =
            value.lowercase().trim().removePrefix("[").removeSuffix("]").substringBefore('%').trimEnd('.')
    }
}

/** One line of a computer's route list: every address of a kind, best kind first. */
data class ComputerRouteRow(val kind: RouteClass, val addresses: List<String>, val state: State) {
    enum class State(val label: String) {
        InUse("In use"),
        Saved("Saved"),
        NoAnswer("No answer"),
        NeedsTailscale("Off on this device"),
        Missing("Not set up"),
    }

    /** "192.168.1.5", or "192.168.1.5 and 2 more" for a computer known on several networks. */
    val addressText: String?
        get() {
            val first = addresses.firstOrNull() ?: return null
            return if (addresses.size == 1) first else "$first and ${addresses.size - 1} more"
        }

    companion object {
        /**
         * [current] is the route in use; [tailscale] is whether this device's own Tailscale is on.
         * A computer known only on its local network also gets a line saying Tailscale isn't set
         * up, so both ways to reach it always show.
         */
        fun rows(routes: List<ComputerRoute>, current: RouteClass?, tailscale: Boolean): List<ComputerRouteRow> {
            val groups = routes.filter { it.kind != RouteClass.Loopback }.groupBy { it.kind }
            val rows =
                RouteClass.entries
                    .mapNotNull { kind ->
                        val group = groups[kind] ?: return@mapNotNull null
                        val state =
                            when {
                                kind == current -> State.InUse
                                kind == RouteClass.Tailnet && !tailscale -> State.NeedsTailscale
                                group.any { it.answers } -> State.Saved
                                else -> State.NoAnswer
                            }
                        ComputerRouteRow(kind, group.map { it.address }.distinct(), state)
                    }
                    .toMutableList()
            if (RouteClass.Lan in groups && RouteClass.Tailnet !in groups)
                rows += ComputerRouteRow(RouteClass.Tailnet, emptyList(), State.Missing)
            return rows
        }
    }
}

/** The one thing a computer row says about its connection. */
enum class ComputerState {
    Connected,
    Connecting,
    Unreachable,
    /** Saved but not connected, and not trying. */
    Idle,
}

object ComputerStatusText {
    /** "Connected · Local network · 12 ms", "Connecting…", "Can’t reach · last connected 5 min ago". */
    fun line(
        state: ComputerState,
        route: String? = null,
        rttMs: Long? = null,
        lastConnected: Long? = null,
        now: Long = System.currentTimeMillis(),
    ): String =
        when (state) {
            ComputerState.Connected ->
                listOfNotNull("Connected", route, rttMs?.let { "$it ms" }).joinToString(" · ")
            ComputerState.Connecting -> "Connecting…"
            ComputerState.Unreachable ->
                lastConnected?.let { "Can’t reach · last connected ${ago(it, now)}" } ?: "Can’t reach"
            ComputerState.Idle ->
                lastConnected?.let { "Last connected ${ago(it, now)}" } ?: "Not connected"
        }

    fun ago(at: Long, now: Long = System.currentTimeMillis()): String {
        val seconds = ((now - at) / 1000).coerceAtLeast(0)
        return when {
            seconds < 60 -> "just now"
            seconds < 3600 -> "${seconds / 60} min ago"
            seconds < 86_400 -> (seconds / 3600).let { if (it == 1L) "1 hour ago" else "$it hours ago" }
            else -> (seconds / 86_400).let { if (it == 1L) "yesterday" else "$it days ago" }
        }
    }

    /**
     * What to do about an unreachable computer, from every route this device knows to it and
     * whether this device's own Tailscale is on.
     */
    fun unreachableTip(routes: Set<RouteClass>, name: String, tailscale: Boolean, usesSsh: Boolean = false): String? {
        if (usesSsh) return "Check that $name is on and that SSH (Remote Login) is allowed, then reconnect."
        if (RouteClass.Tailnet in routes) {
            if (!tailscale)
                return if (RouteClass.Lan in routes) "Turn on Tailscale on this device, or join the same Wi-Fi as $name."
                else "Turn on Tailscale on this device to reach $name."
            return if (RouteClass.Lan in routes)
                "Tried its local network and Tailscale. Check that $name is awake with Zuse and Tailscale on."
            else "Check that $name is awake with Zuse and Tailscale on."
        }
        if (RouteClass.Lan in routes || RouteClass.Loopback in routes)
            return "Join the same Wi-Fi as $name. To reach it from anywhere, set up Tailscale on both devices."
        return if (routes.isEmpty()) null else "Check that $name is on and Zuse is running, then reconnect."
    }
}
