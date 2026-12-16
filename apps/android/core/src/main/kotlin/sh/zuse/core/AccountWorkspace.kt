package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonArray

/**
 * A workspace the signed-in account works in. Cloud chats, repositories and agents belong to one;
 * the account's own computers don't (see docs/adr/0001).
 */
@Serializable
data class AccountWorkspace(val id: String, val name: String? = null, val role: String? = null) {
    val isPersonal: Boolean
        get() = id == PERSONAL_ID

    /** What cloud requests name; null addresses the personal space. */
    val organizationId: String?
        get() = id.takeUnless { isPersonal }

    /** Billing members manage the plan but have no chats to open. */
    val canOpen: Boolean
        get() = role != "billing"

    /** The personal space has no name of its own, so it goes by the account's. */
    fun title(accountName: String?): String =
        name?.trim()?.takeIf { it.isNotEmpty() } ?: if (isPersonal) accountName ?: "Personal" else "Workspace"

    val subtitle: String
        get() {
            val role = (role ?: "member").replaceFirstChar(Char::uppercaseChar)
            return if (isPersonal) "Personal · $role" else role
        }

    companion object {
        /** How the server lists the space an account had before every account worked in a workspace. */
        const val PERSONAL_ID = "personal"
        val Personal = AccountWorkspace(PERSONAL_ID, role = "owner")

        /**
         * The workspace to work in: the one picked before while it can still be opened, else the
         * personal space while it holds anything, else the first workspace.
         */
        fun choose(listed: List<AccountWorkspace>, saved: String?): AccountWorkspace {
            val open = listed.filter { it.canOpen }
            return open.firstOrNull { it.id == saved } ?: open.firstOrNull { it.isPersonal } ?: open.firstOrNull() ?: Personal
        }

        /**
         * What is kept on this phone for [workspace], given the account's own identity, which ends
         * in "personal".
         */
        fun identity(account: String, workspace: AccountWorkspace): String =
            if ('|' !in account) account
            else workspace.organizationId?.let { account.substringBeforeLast('|') + "|" + it } ?: account
    }
}

/** How a cloud chat is shared in its workspace, as the signed-in member sees it. */
@Serializable
data class CloudChatSharing(
    val yourPermission: String,
    val creatorDisplayName: String? = null,
    val canManage: Boolean? = null,
)

val CloudChat.isViewOnly: Boolean
    get() = sharing != null && sharing.yourPermission != "edit"

/** Archiving a shared chat stays with whoever created it. */
val CloudChat.canArchive: Boolean
    get() = sharing?.canManage ?: true

/** Why the chat takes no messages, when it doesn't. */
val CloudChat.viewOnlyNote: String?
    get() =
        if (!isViewOnly) null
        else "View only. ${sharing?.creatorDisplayName?.trim()?.ifEmpty { null } ?: "The creator"} shared this chat with you."

/** The account's workspaces, its personal space included while that holds anything. */
suspend fun CloudClient.accountWorkspaces(): List<AccountWorkspace> {
    val rows =
        request("/v1/workspaces?includePersonal=true").field("workspaces") as? JsonArray
            ?: throw ClientException("Couldn’t read your workspaces.")
    return rows.mapNotNull { runCatching { it.decode<AccountWorkspace>() }.getOrNull() }
}
