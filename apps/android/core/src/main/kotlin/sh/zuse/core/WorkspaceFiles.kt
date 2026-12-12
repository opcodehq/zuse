package sh.zuse.core

import kotlinx.serialization.json.*

/** One file or folder in a chat's checkout (`ListWorkspaceDirectory`). */
data class WorkspaceFileEntry(
    /** Workspace-relative, `/`-separated. */
    val path: String,
    val name: String = path.substringAfterLast('/'),
    val kind: Kind = Kind.File,
    val size: Long? = null,
    val ignored: Boolean = false,
) {
    enum class Kind {
        File,
        Directory,
        Symlink,
    }

    val isDirectory: Boolean
        get() = kind == Kind.Directory

    companion object {
        fun parse(value: JsonElement): WorkspaceFileEntry? {
            val path = value.text("path") ?: return null
            return WorkspaceFileEntry(
                path,
                value.text("name") ?: path.substringAfterLast('/'),
                when (value.text("kind")) {
                    "directory" -> Kind.Directory
                    "symlink" -> Kind.Symlink
                    else -> Kind.File
                },
                value.long("size"),
                value.flag("ignored"),
            )
        }
    }
}

/** Reads a chat's checkout: folder listings, file-name search and file text. */
class WorkspaceFiles(private val rpc: RpcClient, private val chatId: String) {
    /** A folder's entries, folders first. `""` is the checkout's root. */
    suspend fun list(directory: String): List<WorkspaceFileEntry> {
        val entries = mutableListOf<WorkspaceFileEntry>()
        var cursor: String? = null
        // A huge folder comes in pages; stop after a few thousand entries.
        repeat(8) {
            val page =
                rpc.call(
                    "ListWorkspaceDirectory",
                    obj(
                        "chatId" to chatId.json(),
                        "directory" to directory.json(),
                        "cursor" to cursor?.json(),
                    ),
                )
            entries += page.array("entries").mapNotNull(WorkspaceFileEntry::parse)
            cursor = page.text("nextCursor")?.takeIf { it.isNotEmpty() } ?: return FileTree.sorted(entries)
        }
        return FileTree.sorted(entries)
    }

    /** Files and folders whose path matches [query], best first. */
    suspend fun search(query: String, limit: Int = 200): List<WorkspaceFileEntry> =
        (rpc.call(
                "SearchWorkspaceFiles",
                obj("chatId" to chatId.json(), "query" to query.json(), "limit" to limit.json()),
            ) as? JsonArray)
            .orEmpty()
            .mapNotNull(WorkspaceFileEntry::parse)

    /** A file's text, split into lines. A preview the host cut short says so at the end. */
    suspend fun read(path: String): List<String> {
        val file = rpc.call("ReadWorkspaceFile", obj("chatId" to chatId.json(), "path" to path.json()))
        val text = file.text("text") ?: throw ClientException("This file has no readable text content.")
        val shown = if (file.flag("truncated")) "$text\n\n[File preview truncated by host]" else text
        return shown.split('\n')
    }
}

/** A folder tree flattened into the rows on screen. */
object FileTree {
    data class Row(val entry: WorkspaceFileEntry, val depth: Int) {
        val id: String
            get() = entry.path
    }

    /** Folders first, then files, each by name ignoring case. */
    fun sorted(entries: List<WorkspaceFileEntry>): List<WorkspaceFileEntry> =
        entries.sortedWith(
            compareBy<WorkspaceFileEntry> { !it.isDirectory }.thenBy(String.CASE_INSENSITIVE_ORDER) { it.name }
        )

    /** The rows shown for [children] (listings by folder path) with [expanded] folders open. */
    fun rows(
        children: Map<String, List<WorkspaceFileEntry>>,
        expanded: Set<String>,
        root: String = "",
    ): List<Row> {
        val rows = mutableListOf<Row>()
        fun add(folder: String, depth: Int) {
            for (entry in children[folder].orEmpty()) {
                rows += Row(entry, depth)
                if (entry.isDirectory && entry.path in expanded) add(entry.path, depth + 1)
            }
        }
        add(root, 0)
        return rows
    }
}
