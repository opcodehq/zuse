package sh.zuse.core

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.TextStyle
import java.time.temporal.ChronoUnit
import java.util.Locale

enum class ChatStatus(val label: String?) {
    Idle(null),
    Working("Working"),
    NeedsInput("Needs input"),
    Failed("Failed");

    companion object {
        /** Engine runtime states and cloud runtime states, mapped to what a person needs to know. */
        fun from(value: String?): ChatStatus =
            when (value?.lowercase()) {
                "working",
                "running",
                "busy" -> Working
                "awaitinginput",
                "awaiting_input",
                "needsinput" -> NeedsInput
                "errored",
                "failed",
                "error" -> Failed
                else -> Idle
            }
    }
}

/** One chat in the home list, from any place a chat can run (a computer or Zuse Cloud). */
data class ChatRow(
    val key: String,
    val chatId: String,
    val placeKey: String,
    val placeLabel: String,
    val projectKey: String,
    val projectName: String?,
    val title: String,
    val preview: String? = null,
    val status: ChatStatus = ChatStatus.Idle,
    val branch: String? = null,
    val activityAt: Long? = null,
    val archived: Boolean = false,
    /**
     * The engine's repository identity for the chat's project (`Space.repositoryId`). Projects
     * group by [repository] first ([RepositorySpelling.project]).
     */
    val repositoryId: String? = null,
    /** The repository the project is a checkout of, in any spelling, for naming it. */
    val repository: String? = null,
    /** What the row says in place of its age, like a cloud computer waking. */
    val note: String? = null,
)

/** Which chats the home list shows. */
enum class ArchiveFilter(val label: String) {
    Active("Active"),
    Archived("Archived"),
    All("All chats");

    fun shows(row: ChatRow) =
        when (this) {
            Active -> !row.archived
            Archived -> row.archived
            All -> true
        }
}

data class ChatGroup(
    val key: String,
    val title: String,
    /** The computer this group lives on, only when chats from several places are listed. */
    val place: String?,
    val rows: List<ChatRow>,
) {
    /**
     * The rows this group shows. A folded group shows none; an expanded one shows them all;
     * otherwise the first [limit] show, stretched to reach [keeping] (the open chat) so opening an
     * older chat never hides it or moves the rows above it.
     */
    fun page(
        folded: Boolean = false,
        expanded: Boolean = false,
        keeping: String? = null,
        limit: Int = ChatList.PREVIEW_COUNT,
    ): ChatPage {
        if (folded) return ChatPage(emptyList())
        if (rows.size <= limit) return ChatPage(rows)
        if (expanded) return ChatPage(rows, canShowLess = true)
        var shown = limit.coerceAtLeast(0)
        val index = keeping?.let { kept -> rows.indexOfFirst { it.key == kept } } ?: -1
        if (index >= shown) shown = index + 1
        return ChatPage(rows.take(shown), hiddenCount = rows.size - shown)
    }
}

/**
 * What one project group of the chat list shows: its first few chats, the rest behind a "Show N
 * more" row that expands in place, or nothing while the group is folded.
 */
data class ChatPage(
    val rows: List<ChatRow>,
    /** Chats left out of the preview; 0 when every chat shows. */
    val hiddenCount: Int = 0,
    /** The group is expanded past its preview and can fold back with "Show less". */
    val canShowLess: Boolean = false,
) {
    /** The toggle row's label, null when the group is short enough to show whole. */
    val toggleTitle: String?
        get() =
            when {
                hiddenCount > 0 -> "Show $hiddenCount more"
                canShowLess -> "Show less"
                else -> null
            }
}

/** One project as the chat list names it: its short name and, when known, its repository. */
data class ProjectLabelInput(val name: String, val repository: String?)

/**
 * Repository spellings as the desktop sidebar reads them: a remote URL in any form, or an
 * identity like `github.com/owner/repo`.
 */
object RepositorySpelling {
    /**
     * The repository as lowercase `host/owner/repo`, from https, ssh or scp-style remotes, with or
     * without `.git`. Null for anything that isn't a repository location, such as the local-only
     * identities `commit:<sha>` and `local:<hash>` an engine stamps on a checkout.
     */
    fun key(spelling: String): String? {
        var text = spelling.trim().lowercase()
        var scheme = false
        for (prefix in listOf("https://", "http://", "ssh://", "git://")) {
            if (text.startsWith(prefix)) {
                text = text.removePrefix(prefix)
                scheme = true
                break
            }
        }
        // `git@github.com:owner/repo` and `user@host/owner/repo`.
        val at = text.indexOf('@')
        if (at >= 0 && !text.substring(0, at).contains('/')) text = text.substring(at + 1)
        // The authority ends at the first `/` of a URL, or at the `:` of the scp form
        // (`host:owner/repo`); a URL's `:port` is dropped.
        val colon = text.indexOf(':')
        val slash = text.indexOf('/')
        val authority: String
        var path: String
        if (colon >= 0 && !scheme && (slash < 0 || colon < slash)) {
            authority = text.substring(0, colon)
            path = text.substring(colon + 1)
        } else if (slash >= 0) {
            authority = text.substring(0, slash)
            path = text.substring(slash + 1)
        } else return null
        val host = authority.substringBefore(':')
        path = path.trimEnd('/').removeSuffix(".git")
        val parts = path.split('/').filter { it.isNotEmpty() }
        if (parts.size < 2 || !host.contains('.')) return null
        return host + "/" + parts.joinToString("/")
    }

    /**
     * The repository a folder is a checkout of: its remote, with the in-repository path for a
     * subfolder. Clones share the remote, while the engine's `repositoryId` changes form with a
     * shallow clone, so the id only stands in without one.
     */
    fun project(id: String?, remote: String?): String? {
        // Callers without a remote may pass the id as the repository's spelling.
        val repository = remote?.takeIf { it != id }?.let(::key) ?: return id
        val base = id.orEmpty().removePrefix("commit:").removePrefix("local:")
        return if (':' in base) repository + ":" + base.substringAfter(':') else repository
    }

    /** `owner/repo` for a repository spelling, in its own case. Null when it isn't a repository. */
    fun ownerAndName(spelling: String): String? {
        if (key(spelling) == null) return null
        var text = spelling.trim().trimEnd('/')
        if (text.lowercase().endsWith(".git")) text = text.dropLast(4)
        val parts = text.split('/', ':').filter { it.isNotEmpty() }
        if (parts.size < 2) return null
        return parts[parts.size - 2] + "/" + parts.last()
    }

    /** The last segment of a name like `acme/web`: what a project heading calls it. */
    fun shortName(name: String?): String? =
        name?.trim()?.trimEnd('/')?.substringAfterLast('/')?.takeIf { it.isNotEmpty() }
}

object ChatList {
    const val NO_PROJECT = "No project"

    /** Groups chats by project, newest activity first, filtered by place and a search query. */
    /** Must match the view model's place key for Zuse Cloud. */
    const val CLOUD_PLACE = "cloud"

    fun groups(
        rows: List<ChatRow>,
        query: String = "",
        place: String? = null,
        archive: ArchiveFilter = ArchiveFilter.Active,
    ): List<ChatGroup> {
        val needle = query.trim()
        val visible =
            rows
                .filter { place == null || it.placeKey == place }
                .filter(archive::shows)
                .filter {
                    needle.isEmpty() ||
                        it.title.contains(needle, true) ||
                        it.preview?.contains(needle, true) == true ||
                        it.branch?.contains(needle, true) == true ||
                        (it.projectName ?: NO_PROJECT).contains(needle, true)
                }
                .distinctBy { it.key }
        // Cloud chats are ordinary chats: they join their repository's group (marked by an icon on
        // the row) and never make the list look like it spans several computers.
        val computers = visible.filter { it.placeKey != CLOUD_PLACE }
        val severalPlaces = computers.map { it.placeKey }.distinct().size > 1
        // Clones and worktrees of one repository fold into one project on each computer.
        fun computerKey(row: ChatRow) =
            RepositorySpelling.project(row.repositoryId, row.repository)
                ?.takeIf { row.projectKey != CanonicalWorkspace.PROJECTLESS }
                ?.let { "${row.placeKey}|repo:$it" } ?: "${row.placeKey}|${row.projectKey}"
        val groupOfRepository = HashMap<String, String>()
        computers.forEach { row ->
            val key = computerKey(row)
            listOfNotNull(row.repository, row.repositoryId).mapNotNull(RepositorySpelling::key).forEach {
                groupOfRepository.putIfAbsent(it, key)
            }
        }
        // A cloud chat joins the computer project checked out from its repository, never one that
        // merely shares a name; otherwise its repository gets a group of its own.
        fun key(row: ChatRow): String {
            if (row.placeKey != CLOUD_PLACE) return computerKey(row)
            val wanted = row.repository?.let(RepositorySpelling::key)
            // A subfolder project carries the same remote; the repository's root comes first.
            wanted
                ?.let { repo -> computers.firstOrNull { RepositorySpelling.project(it.repositoryId, it.repository) == repo } }
                ?.let { return computerKey(it) }
            wanted?.let(groupOfRepository::get)?.let { return it }
            return "$CLOUD_PLACE|" + (wanted ?: (row.projectName ?: CloudChat.UNKNOWN_REPOSITORY).lowercase())
        }
        val newestFirst =
            compareByDescending<ChatRow> { it.activityAt ?: Long.MIN_VALUE }
                .thenBy { it.title.lowercase() }
        val grouped =
            visible
                .groupBy(::key)
                .map { (key, chats) -> key to chats.sortedWith(newestFirst) }
                .sortedWith(
                    compareByDescending<Pair<String, List<ChatRow>>> {
                            it.second.first().activityAt ?: Long.MIN_VALUE
                        }
                        .thenBy { (it.second.first().projectName ?: NO_PROJECT).lowercase() }
                )
        // Names that would repeat across repositories read `owner/repo`.
        val representatives =
            grouped.map { (_, chats) -> chats.firstOrNull { it.placeKey != CLOUD_PLACE } ?: chats.first() }
        val labels =
            projectLabels(
                grouped.mapIndexed { index, (_, chats) ->
                    val first = representatives[index]
                    val name = first.projectName?.takeIf { it.isNotBlank() }
                    ProjectLabelInput(
                        (if (first.placeKey == CLOUD_PLACE) RepositorySpelling.shortName(name) else name) ?: NO_PROJECT,
                        chats.firstNotNullOfOrNull { it.repository ?: it.repositoryId },
                    )
                }
            )
        return grouped.mapIndexed { index, (key, chats) ->
            val first = representatives[index]
            ChatGroup(
                key,
                labels[index],
                if (severalPlaces && first.placeKey != CLOUD_PLACE) first.placeLabel else null,
                chats,
            )
        }
    }

    /** Chats a project group shows before "Show N more". */
    const val PREVIEW_COUNT = 6

    /**
     * Labels for a list of projects: each keeps its short name unless another project of a
     * different repository has the same one (ignoring case); then every repository-backed project
     * of that name reads `owner/repo` ("opcodehq/zuse" and "swarajbachu/zuse" instead of two "zuse").
     */
    fun projectLabels(projects: List<ProjectLabelInput>): List<String> {
        val repositories = HashMap<String, MutableSet<String>>()
        projects.forEach { project ->
            // A project without a repository counts as one more spelling, so it collides too.
            val key = project.repository?.let(RepositorySpelling::key).orEmpty()
            repositories.getOrPut(project.name.lowercase()) { mutableSetOf() } += key
        }
        return projects.map { project ->
            if ((repositories[project.name.lowercase()]?.size ?: 0) <= 1) project.name
            else project.repository?.let(RepositorySpelling::ownerAndName) ?: project.name
        }
    }

    /** The line under a chat title: what needs attention first, then the latest message. */
    fun detail(row: ChatRow): String? =
        row.status.label?.let { if (row.status == ChatStatus.Working) "Working…" else it }
            ?: row.preview?.lineSequence()?.map { it.trim() }?.firstOrNull { it.isNotEmpty() }

    fun parseTime(value: String?): Long? =
        value?.let { runCatching { Instant.parse(it).toEpochMilli() }.getOrNull() }

    /** Compact chat-list time: now, 5m, 3h, Yesterday, Mon, 12 Nov, 12 Nov 2025. */
    fun relativeTime(
        at: Long?,
        now: Long = System.currentTimeMillis(),
        zone: ZoneId = ZoneId.systemDefault(),
        locale: Locale = Locale.getDefault(),
    ): String {
        if (at == null) return ""
        val elapsed = now - at
        if (elapsed < 60_000) return "now"
        if (elapsed < 3_600_000) return "${elapsed / 60_000}m"
        val then = Instant.ofEpochMilli(at).atZone(zone)
        val today = Instant.ofEpochMilli(now).atZone(zone).toLocalDate()
        val days = ChronoUnit.DAYS.between(then.toLocalDate(), today)
        return when {
            days <= 0L -> "${elapsed / 3_600_000}h"
            days == 1L -> "Yesterday"
            days < 7L -> then.dayOfWeek.getDisplayName(TextStyle.SHORT, locale)
            then.year == today.year -> DateTimeFormatter.ofPattern("d MMM", locale).format(then)
            else -> DateTimeFormatter.ofPattern("d MMM yyyy", locale).format(then)
        }
    }
}

/** How a new chat checks out its project. A chat without a project can only work locally. */
enum class CheckoutMode(val label: String) {
    Local("Work locally"),
    Worktree("New worktree"),
    Branch("Existing branch");

    companion object {
        fun available(projectId: String?): List<CheckoutMode> =
            if (projectId == null || projectId == CanonicalWorkspace.PROJECTLESS) listOf(Local)
            else entries

        /** The last choice for this project when it is still possible, otherwise working locally. */
        fun default(projectId: String?, remembered: Map<String, String>): CheckoutMode {
            val previous =
                projectId
                    ?.let(remembered::get)
                    ?.let { name -> entries.firstOrNull { it.name == name } }
            return previous?.takeIf { it in available(projectId) } ?: Local
        }
    }
}

/**
 * Whether a failed request may have reached the host. Only those are uncertain: a request the
 * client refused to send, or one the host answered with a rejection, certainly did not run.
 */
object RequestOutcome {
    fun uncertain(failure: Throwable): Boolean =
        failure !is RpcRequestFailure && failure !is IllegalArgumentException
}
