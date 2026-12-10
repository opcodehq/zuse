package sh.zuse.android

import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** A GitHub repository behind one of the open computer's projects. */
data class PullRequestRepository(val slug: String, val project: String)

/**
 * Pull requests for the open computer: which repositories its projects point at, the open count, and
 * every read and write the pull request screens make. All of it goes through the computer's own
 * `gh`, so nothing here talks to GitHub directly.
 */
class PullRequestStore(private val workspace: WorkspaceViewModel) {
    var repositories by mutableStateOf<List<PullRequestRepository>>(emptyList())
        private set

    /** The repositories are being found, or are about to be. */
    var resolvingRepositories by mutableStateOf(true)
        private set

    /** Open pull requests across every repository, once counted. */
    var openCount by mutableStateOf<Int?>(null)
        private set

    /** Rows seen in a listing, by URL: the detail read has no opening date of its own. */
    val known = mutableStateMapOf<String, PullRequestListItem>()

    /** A pull request link tapped outside the pull request screens, shown over the app. */
    var linked by mutableStateOf<PullRequestLink?>(null)

    /** Whether the open computer can list pull requests (a canonical engine). */
    val available: Boolean
        get() = workspace.connected && workspace.paneClient != null

    /** Changes with each connection and computer, for screens to [prepare] again. */
    val connectionKey: Any
        get() = listOf(workspace.source, workspace.connected)

    private var resolvedKey: Any? = null
    private val resolving = Mutex()

    private suspend fun call(request: PullRequestCommands.Request): JsonElement {
        if (!available) throw ClientException("Connect to your computer to see pull requests.")
        return workspace.browseCall(request.method, request.payload)
    }

    /**
     * Finds the computer's repositories, once per connection. Asking costs a lookup per project, so
     * only a screen that shows pull requests asks.
     */
    suspend fun prepare() {
        if (!available) {
            detach()
            resolvingRepositories = false
            return
        }
        resolving.withLock {
            if (resolvedKey == connectionKey) return
            // Another computer or connection: the last one's repositories and count don't apply.
            if (shownKey != connectionKey) detach()
            resolveRepositories()
        }
    }

    /** The connection whose repositories and count are shown. */
    private var shownKey: Any? = null

    /** Forgets the last connection's repositories and count, as iPhone does on detaching. */
    private fun detach() {
        shownKey = connectionKey
        resolvedKey = null
        resolvingRepositories = true
        repositories = emptyList()
        openCount = null
    }

    /** Every local project's GitHub repository, in project order, without duplicates. */
    suspend fun resolveRepositories() {
        if (!available) return
        val key = connectionKey
        resolvingRepositories = true
        try {
            val identity = workspace.browseCall("EngineInfo").text("deviceId")
            val spaces =
                (workspace.browseStream("WatchSpaces").first() as? JsonArray).orEmpty().filter {
                    identity == null || it.text("deviceId") == identity
                }
            val found = mutableListOf<PullRequestRepository>()
            for (space in spaces) {
                val path = space.text("path")?.takeIf { it.isNotEmpty() } ?: continue
                val slug =
                    try {
                        (call(PullRequestCommands.repository(path)) as? JsonPrimitive)?.contentOrNull
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (_: Exception) {
                        null
                    }
                if (
                    slug == null ||
                        !PullRequestLink.validRepository(slug) ||
                        found.any { it.slug.equals(slug, ignoreCase = true) }
                )
                    continue
                found += PullRequestRepository(slug, space.text("name") ?: path.substringAfterLast('/'))
            }
            if (key != connectionKey) return
            repositories = found
            resolvedKey = key
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            // Projects stay unknown; the list explains how to add one.
        } finally {
            resolvingRepositories = false
        }
    }

    fun setOpenCount(count: Int) {
        openCount = count
    }

    /** One page for one repository. */
    suspend fun page(
        repository: String,
        filter: PullRequestFilter,
        after: String? = null,
        refresh: Boolean = false,
        cached: Boolean = false,
    ): PullRequestPage {
        val page =
            PullRequestPage.from(call(PullRequestCommands.listPage(repository, filter, after, refresh, cached)))
        if (known.size > 2000) known.clear()
        page.items.forEach { known[it.url] = it }
        return page
    }

    suspend fun detail(link: PullRequestLink, refresh: Boolean = false): PullRequestDetail =
        PullRequestDetail.from(call(PullRequestCommands.detail(link, refresh)))
            ?: throw ClientException("This pull request couldn't be read.")

    /** Live snapshots of one pull request. */
    fun watch(link: PullRequestLink): Flow<PullRequestFrame> {
        val request = PullRequestCommands.watch(link)
        return workspace.browseStream(request.method, request.payload).map(PullRequestFrame::from)
    }

    suspend fun diff(link: PullRequestLink, head: String, base: String): List<PullRequestDiffFile> {
        val patch = (call(PullRequestCommands.diff(link, head, base)) as? JsonPrimitive)?.contentOrNull.orEmpty()
        return withContext(Dispatchers.Default) { PullRequestDiff.parse(patch) }
    }

    /** The pull request for a chat's checkout and branch, resolved on the chat's computer. */
    suspend fun checkoutPullRequest(chatId: String): PullRequestCheckoutSummary? {
        if (!available) return null
        return try {
            val chat =
                (workspace.browseStream("WatchChats").first() as? JsonArray)?.firstOrNull { it.text("id") == chatId }
                    ?: return null
            val cwd = chat.text("cwd")?.takeIf { it.isNotEmpty() } ?: return null
            val request = PullRequestCommands.checkout(cwd, chat.text("branch"))
            PullRequestCheckoutSummary.from(workspace.browseStream(request.method, request.payload).first())
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            null
        }
    }

    /** Each chat checkout's pull request, as last looked up; `null` means none. */
    val checkouts = mutableStateMapOf<String, PullRequestCheckoutSummary?>()
    private val checkoutAsked = HashMap<String, Long>()

    /** Looks up a chat checkout's pull request again, at most every 30 seconds. */
    fun refreshCheckout(chatId: String, scope: CoroutineScope) {
        val now = System.currentTimeMillis()
        if (!available || now - (checkoutAsked[chatId] ?: 0) < 30_000) return
        checkoutAsked[chatId] = now
        scope.launch { checkouts[chatId] = checkoutPullRequest(chatId) }
    }

    // Writes (explicit user actions, sent once)

    suspend fun comment(link: PullRequestLink, body: String): PullRequestComment {
        val request = PullRequestCommands.comment(link, body)
        return PullRequestCommands.post(request) { method, payload -> workspace.browseCall(method, payload) }
    }

    /** Returns GitHub's reason when it declined. */
    suspend fun update(link: PullRequestLink, update: PullRequestUpdate, head: String): String? {
        val request = PullRequestCommands.update(link, update, head)
        return PullRequestCommands.send(request) { method, payload -> workspace.browseCall(method, payload) }
    }
}

/**
 * The open computer's pull requests: every repository its projects point at, merged into one list,
 * grouped the way the desktop board groups them.
 */
class PullRequestListModel(private val store: PullRequestStore) {
    var items by mutableStateOf<List<PullRequestListItem>>(emptyList())
        private set

    var total by mutableStateOf<Int?>(null)
        private set

    var loading by mutableStateOf(false)
        private set

    var loadingMore by mutableStateOf(false)
        private set

    var error by mutableStateOf<String?>(null)
        private set

    /** Repositories that failed while others loaded. */
    var failures by mutableStateOf<Map<String, String>>(emptyMap())
        private set

    private var cursors by mutableStateOf<Map<String, String>>(emptyMap())
    private var generation = 0

    val hasMore: Boolean
        get() = cursors.isNotEmpty()

    /**
     * Shows the engine's stored first pages at once, then reads them again when they've aged past a
     * minute. `refresh` always asks the provider.
     */
    suspend fun load(filter: PullRequestFilter, repository: String?, refresh: Boolean = false, cached: Boolean = true) {
        val current = ++generation
        val repositories = store.repositories.map { it.slug }.filter { repository == null || it == repository }
        loading = true
        error = null
        cursors = emptyMap()
        try {
            if (repositories.isEmpty()) {
                items = emptyList()
                total = 0
                return
            }
            val useCache = cached && !refresh
            val results = coroutineScope {
                repositories
                    .map { slug ->
                        async {
                            slug to
                                try {
                                    Result.success(store.page(slug, filter, refresh = refresh, cached = useCache))
                                } catch (cancelled: CancellationException) {
                                    throw cancelled
                                } catch (failure: Exception) {
                                    Result.failure(failure)
                                }
                        }
                    }
                    .awaitAll()
            }
            if (current != generation) return
            val loaded = mutableListOf<PullRequestListItem>()
            val next = mutableMapOf<String, String>()
            val failed = mutableMapOf<String, String>()
            var counts = 0
            var stale = false
            for ((slug, result) in results) {
                result
                    .onSuccess { page ->
                        loaded += page.items
                        counts += page.totalCount ?: page.items.size
                        page.nextCursor?.let { next[slug] = it }
                        val fetched = page.fetchedAt
                        if (useCache && fetched != null && java.time.Instant.now().epochSecond - fetched.epochSecond > 60)
                            stale = true
                    }
                    .onFailure { failed[slug] = PullRequestErrorText.readable(it) }
            }
            items = sorted(loaded)
            total = counts
            cursors = next
            failures = failed
            if (loaded.isEmpty()) error = failed.values.firstOrNull()
            if (stale) {
                loading = false
                load(filter, repository, cached = false)
            }
        } finally {
            if (current == generation) loading = false
        }
    }

    suspend fun loadMore(filter: PullRequestFilter) {
        if (loading || loadingMore || cursors.isEmpty()) return
        loadingMore = true
        val current = generation
        try {
            for ((slug, cursor) in cursors) {
                try {
                    val page = store.page(slug, filter, after = cursor)
                    if (current != generation) return
                    val seen = items.map { it.url }.toSet()
                    items = sorted(items + page.items.filter { it.url !in seen })
                    cursors = page.nextCursor?.let { cursors + (slug to it) } ?: (cursors - slug)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    if (current != generation) return
                    failures = failures + (slug to PullRequestErrorText.readable(failure))
                    cursors = cursors - slug
                }
            }
        } finally {
            loadingMore = false
        }
    }

    private fun sorted(items: List<PullRequestListItem>) =
        items.sortedByDescending { it.updatedAt ?: java.time.Instant.MIN }
}

/**
 * One open pull request page: the full read, live snapshots from `WatchChangeRequest`, its diff, and
 * the comment and merge actions.
 */
class PullRequestDetailModel(val link: PullRequestLink, private val store: PullRequestStore) {
    var detail by mutableStateOf<PullRequestDetail?>(null)
        private set

    var loading by mutableStateOf(false)
        private set

    var error by mutableStateOf<String?>(null)
        private set

    /** A live-update failure; the last good snapshot stays on screen. */
    var watchError by mutableStateOf<String?>(null)
        private set

    var files by mutableStateOf<List<PullRequestDiffFile>?>(null)
        private set

    var filesError by mutableStateOf<String?>(null)
        private set

    /** When it was opened, from a listing: the detail read has no opening date of its own. */
    val createdAt: java.time.Instant?
        get() = store.known[link.url]?.createdAt

    private var filesRevision: String? = null
    private var fullLoad: Job? = null

    /** The full read, review threads included. */
    suspend fun load(refresh: Boolean = false) {
        loading = detail == null
        try {
            detail = store.detail(link, refresh)
            error = null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (detail == null) error = PullRequestErrorText.readable(failure)
        } finally {
            loading = false
        }
    }

    /** Follows live snapshots for as long as the page is visible, reconnecting with backoff. */
    suspend fun watch() = coroutineScope {
        val backoff = RetryBackoff()
        while (isActive) {
            val started = System.currentTimeMillis()
            try {
                store.watch(link).collect { apply(it, this) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                watchError = PullRequestErrorText.readable(failure)
            }
            delay(backoff.nextDelay(System.currentTimeMillis() - started).coerceAtLeast(1_000))
        }
    }

    private fun apply(frame: PullRequestFrame, scope: CoroutineScope) {
        if (frame.reset) {
            scheduleFullLoad(scope)
            return
        }
        frame.error?.let { watchError = PullRequestErrorText.readable(it) }
        var snapshot = frame.snapshot ?: return
        if (frame.refreshing) return
        watchError = null
        val current = detail
        if (current == null) {
            detail = snapshot
            scheduleFullLoad(scope)
            return
        }
        // Snapshots are summary reads: keep the threads from the full read while the head holds.
        val sameHead = snapshot.headRefOid == current.headRefOid
        if (snapshot.reviewThreads == null && sameHead) snapshot = snapshot.copy(reviewThreads = current.reviewThreads)
        val discussionChanged =
            snapshot.comments.size != current.comments.size || snapshot.reviews.size != current.reviews.size
        if (snapshot == current) return
        detail = snapshot
        if (!sameHead || discussionChanged) scheduleFullLoad(scope)
    }

    private fun scheduleFullLoad(scope: CoroutineScope) {
        fullLoad?.cancel()
        fullLoad = scope.launch { load() }
    }

    /** The diff, pinned to the head and base on screen; reloaded when either moves. */
    suspend fun loadFiles(force: Boolean = false) {
        val detail = detail ?: return
        val revision = detail.headRefOid + ".." + detail.baseRefOid
        if (!force && filesRevision == revision && files != null) return
        try {
            val parsed = store.diff(link, detail.headRefOid, detail.baseRefOid)
            val now = this.detail ?: return
            if (now.headRefOid + ".." + now.baseRefOid != revision) return
            files = parsed
            filesRevision = revision
            filesError = null
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            filesError = PullRequestErrorText.readable(failure)
        }
    }

    /** Posts a comment and shows the one GitHub stored. */
    suspend fun comment(body: String) {
        val comment = store.comment(link, body)
        val current = detail ?: return
        if (comment.id.isEmpty() || current.comments.none { it.id == comment.id })
            detail = current.copy(comments = current.comments + comment)
    }

    /**
     * Sends against [head], the commit the user confirmed; refuses if newer commits have arrived.
     * Returns GitHub's reason when it declined.
     */
    suspend fun update(update: PullRequestUpdate, head: String): String? {
        val detail = detail ?: throw ClientException("Refresh the pull request first.")
        if (detail.headRefOid != head) throw ClientException("New commits arrived. Review them before trying again.")
        val refusal = store.update(link, update, head)
        load(refresh = true)
        return refusal
    }
}
