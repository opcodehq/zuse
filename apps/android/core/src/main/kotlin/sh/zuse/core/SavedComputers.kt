package sh.zuse.core

import java.net.URI

/** A computer as the list shows it, to tell when an older entry of one is still around. */
data class ListedComputer(
    val key: String,
    val name: String,
    /** Host and port it was paired at. */
    val endpoint: String?,
    val connected: Boolean,
)

/**
 * Keeps one entry per computer. A computer is its verified id; a pairing and the account are two
 * ways to the same one.
 */
object SavedComputers {
    /** Host and port of a pairing, without the invitation its path names; null through a tunnel. */
    fun endpoint(device: SavedDevice): String? =
        if (device.tunnel) null
        else
            runCatching { URI(device.address) }.getOrNull()?.let { uri ->
                val host = uri.host?.lowercase() ?: return@let null
                "$host:${if (uri.port != -1) uri.port else if (uri.scheme in setOf("wss", "https")) 443 else 80}"
            }

    /**
     * The entries [device] takes the place of: the same computer's, and one at its address that
     * never got to say which computer it is for.
     */
    fun replacedBy(device: SavedDevice, saved: List<SavedDevice>): List<SavedDevice> {
        val endpoint = endpoint(device)
        return saved.filter { old ->
            old.id == device.id ||
                (old.environmentId != null && old.environmentId == device.environmentId) ||
                (old.environmentId == null && endpoint != null && endpoint(old) == endpoint)
        }
    }

    /** The account's computers that aren't paired too, which are listed once, as the paired one. */
    fun unpaired(environments: List<RemoteEnvironment>, paired: List<SavedDevice>): List<RemoteEnvironment> {
        val ids = paired.mapNotNull { it.environmentId }.toSet()
        return environments.filter { it.environmentId !in ids }
    }

    /**
     * Entries that look like an earlier life of a connected computer, with that computer's key:
     * set up again it has a new identity, so its old entry never connects again. Two computers can
     * share a name, so this is only ever a suggestion.
     */
    fun outdated(computers: List<ListedComputer>): Map<String, String> =
        computers
            .filterNot { it.connected }
            .mapNotNull { old ->
                val name = comparableName(old.name)
                computers
                    .firstOrNull {
                        it.connected &&
                            ((name != null && comparableName(it.name) == name) ||
                                (old.endpoint != null && it.endpoint == old.endpoint))
                    }
                    ?.let { old.key to it.key }
            }
            .toMap()

    private fun comparableName(name: String): String? =
        name.trim().lowercase().removeSuffix(".local").takeIf { it.isNotEmpty() && it != "computer" }
}
