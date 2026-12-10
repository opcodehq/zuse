package sh.zuse.core

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlinx.serialization.json.*

/**
 * A device paired with a computer, as `ListPairings` reports it (`PeerMetadata`). Timestamps are
 * Unix seconds. Unredeemed invitations carry an expiry.
 */
data class PairedDevice(
    val id: String,
    val label: String,
    val createdAt: Long,
    val expiresAt: Long? = null,
    val pairedAt: Long? = null,
) {
    val displayName: String
        get() = label.ifEmpty { "Paired device" }

    val isPaired: Boolean
        get() = pairedAt != null

    companion object {
        /** The devices that redeemed an invitation, newest first. */
        fun list(result: JsonElement): List<PairedDevice> =
            (result as? JsonArray)
                .orEmpty()
                .mapNotNull { row ->
                    val id = row.text("id")?.takeIf { it.isNotEmpty() } ?: return@mapNotNull null
                    PairedDevice(
                        id,
                        row.text("label").orEmpty(),
                        row.long("createdAt") ?: 0,
                        row.long("expiresAt"),
                        row.long("pairedAt"),
                    )
                }
                .filter { it.isPaired }
                .sortedByDescending { it.createdAt }
    }
}

/** A fresh invitation from `CreatePairing`: one link another device opens or scans. */
data class PairingInvitation(val pairId: String, val link: String, val expiresAt: Long) {
    companion object {
        /** Reads `CreatePairing`'s result; [now] and [PairingInvitation.expiresAt] are epoch ms. */
        fun parse(result: JsonElement, now: Long = System.currentTimeMillis()): PairingInvitation {
            val peer = result.field("peer")
            val pairId = peer.text("id")?.takeIf { it.isNotEmpty() }
            val fragment = result.text("fragment")?.takeIf { it.startsWith("#pair=") }
            val origin = result.text("origin")
            val expiry = peer.long("expiresAt")
            if (pairId == null || fragment == null || origin == null || expiry == null)
                throw ClientException(
                    "This computer has no address another device can reach. Turn on Wi-Fi or Tailscale access in its Remote access settings."
                )
            val link = if (origin.endsWith("/")) origin + fragment else "$origin/$fragment"
            if (!Endpoint.isNativeInvitation(link))
                throw ClientException("The computer returned an invalid pairing link. Try again.")
            val expiresAt = expiry * 1000
            if (expiresAt <= now) throw ClientException("The computer returned an expired pairing link. Try again.")
            return PairingInvitation(pairId, link, expiresAt)
        }

        /** The label the computer shows for the device that redeems this invitation. */
        fun label(
            at: Long = System.currentTimeMillis(),
            zone: ZoneId = ZoneId.systemDefault(),
            locale: Locale = Locale.getDefault(),
        ): String = "Device added " + DateTimeFormatter.ofPattern("d MMM, HH:mm", locale).format(Instant.ofEpochMilli(at).atZone(zone))
    }
}
