package sh.zuse.core

import java.util.UUID

/** What the New Zapper sheet collects, and the `create` config it becomes. */
data class ZapperDraft(
    /** Client-minted; also seeds the default look. */
    val zapperID: String = UUID.randomUUID().toString().lowercase(),
    /** One envelope for every attempt, so a retry after a lost answer can't create twice. */
    val commandID: String = UUID.randomUUID().toString().lowercase(),
    val name: String = "",
    val purpose: String = "",
    val projectID: String? = null,
    val harness: String? = null,
    val model: String? = null,
    val avatar: ZapperAvatar = ZapperMascots.defaultAvatar(zapperID),
    val maxConcurrentWorkers: Int = 4,
    val maxFollowups: Int = 3,
) {
    val trimmedName: String
        get() = name.trim()

    /** Mirrors the engine's checks so the confirm button is only on when `create` can pass. */
    val isValid: Boolean
        get() {
            val name = trimmedName
            if (name.isEmpty() || name.toByteArray().size > 256 || purpose.toByteArray().size > 65_536) return false
            if (projectID.isNullOrEmpty() || projectID == CanonicalWorkspace.PROJECTLESS) return false
            if (harness.isNullOrEmpty()) return false
            return maxConcurrentWorkers in 1..32 && maxFollowups in 0..32
        }

    /** The next mascot and colour, so each tap of "Change look" shows a different face. */
    fun nextLook(): ZapperDraft {
        val mascots = ZapperMascots.mascots
        val colors = ZapperMascots.colors
        val (mascot, color) = ZapperMascots.resolve(avatar)
        val m = mascots.indexOf(mascot).coerceAtLeast(0)
        val c = colors.indexOf(color).coerceAtLeast(0)
        return copy(avatar = ZapperAvatar(mascots[(m + 1) % mascots.size].id, colors[(c + 1) % colors.size].id))
    }

    /**
     * The config to send with `create`. The Zapper lives on [homeDeviceID] (the engine that receives
     * the command) and its threads run there too; the project's repository lives on
     * [repositoryDeviceID]. Null until the draft is valid.
     */
    fun config(homeDeviceID: String, repositoryDeviceID: String): ZapperConfig? {
        if (!isValid || homeDeviceID.isEmpty()) return null
        val projectID = projectID ?: return null
        val harness = harness ?: return null
        val model = model?.trim()?.takeIf { it.isNotEmpty() }
        return ZapperConfig(
            name = trimmedName,
            purpose = purpose.trim(),
            homeDeviceId = homeDeviceID,
            repositories = listOf(ZapperRepository(repositoryDeviceID.ifEmpty { homeDeviceID }, projectID)),
            coordinatorModel = ZapperModel(harness, model),
            workerDeviceId = homeDeviceID,
            maxConcurrentWorkers = maxConcurrentWorkers,
            maxFollowups = maxFollowups,
            avatar = avatar,
        )
    }

    /** The `create` command for this draft. `create` carries no expected revision. */
    fun command(homeDeviceID: String, repositoryDeviceID: String): ZapperCommand? =
        config(homeDeviceID, repositoryDeviceID)?.let {
            ZapperCommand(zapperID, null, ZapperAction.Create(it), commandID)
        }
}
