package sh.zuse.core

/**
 * One file of a pull request's unified diff (`gh pr diff`), split into hunks so the viewer can show
 * "N unmodified lines" between them. Line text carries no `+`/`-`/space prefix.
 */
data class PullRequestDiffFile(
    val path: String,
    val oldPath: String? = null,
    val change: Change = Change.Modified,
    val binary: Boolean = false,
    val hunks: List<PullRequestDiffHunk> = emptyList(),
) {
    enum class Change {
        Added,
        Deleted,
        Renamed,
        Modified,
    }

    val additions: Int
        get() = hunks.sumOf { hunk -> hunk.lines.count { it.kind == DiffLine.Kind.ADDITION } }

    val deletions: Int
        get() = hunks.sumOf { hunk -> hunk.lines.count { it.kind == DiffLine.Kind.DELETION } }

    val fileName: String
        get() = path.substringAfterLast('/')

    /** The containing folder, empty at the repository root. */
    val directory: String
        get() = if ('/' in path) path.substringBeforeLast('/') else ""

    val fileExtension: String
        get() {
            val name = fileName
            val dot = name.lastIndexOf('.')
            return if (dot <= 0) "" else name.substring(dot + 1).lowercase()
        }
}

data class PullRequestDiffHunk(
    val id: Int,
    val oldStart: Int,
    val oldCount: Int,
    val newStart: Int,
    val newCount: Int,
    /** The function or scope GitHub prints after the second `@@`. */
    val context: String,
    val lines: List<DiffLine>,
    /** Unchanged lines between the previous hunk (or the top of the file) and this one. */
    val hiddenBefore: Int,
)

object PullRequestDiff {
    private class FileBuilder(var path: String, var oldPath: String?) {
        var change = PullRequestDiffFile.Change.Modified
        var binary = false
        val hunks = mutableListOf<PullRequestDiffHunk>()

        fun build() = PullRequestDiffFile(path, oldPath, change, binary, hunks.toList())
    }

    private class HunkBuilder(val header: HunkHeader, val id: Int, val hiddenBefore: Int) {
        val lines = mutableListOf<DiffLine>()

        fun build() =
            PullRequestDiffHunk(
                id,
                header.oldStart,
                header.oldCount,
                header.newStart,
                header.newCount,
                header.context,
                lines.toList(),
                hiddenBefore,
            )
    }

    fun parse(patch: String): List<PullRequestDiffFile> {
        val files = mutableListOf<PullRequestDiffFile>()
        var current: FileBuilder? = null
        var hunk: HunkBuilder? = null
        var old = 0
        var new = 0

        fun closeHunk() {
            hunk?.let { current?.hunks?.add(it.build()) }
            hunk = null
        }
        fun closeFile() {
            closeHunk()
            current?.let { files += it.build() }
            current = null
        }

        for (line in patch.split('\n')) {
            val text = line.removeSuffix("\r")
            if (text.startsWith("diff --git ")) {
                closeFile()
                val (a, b) = headerPaths(text.removePrefix("diff --git "))
                current = FileBuilder(b ?: a ?: "", if (a != null && b != null && a != b) a else null)
                continue
            }
            val file = current ?: continue
            val open = hunk
            if (open != null && !text.startsWith("@@ ")) {
                // Inside a hunk: body lines until its counts are used up.
                if (text.startsWith("\\")) continue
                val body = text.drop(1)
                open.lines +=
                    when {
                        text.startsWith("+") -> DiffLine(body, DiffLine.Kind.ADDITION, null, new++)
                        text.startsWith("-") -> DiffLine(body, DiffLine.Kind.DELETION, old++, null)
                        else -> DiffLine(body, DiffLine.Kind.CONTEXT, old++, new++)
                    }
                if (old >= open.header.oldStart + open.header.oldCount && new >= open.header.newStart + open.header.newCount)
                    closeHunk()
                continue
            }
            if (text.startsWith("@@ ")) {
                closeHunk()
                val header = HunkHeader.parse(text) ?: continue
                val previousEnd = file.hunks.lastOrNull()?.let { it.newStart + it.newCount } ?: 1
                old = header.oldStart
                new = header.newStart
                hunk = HunkBuilder(header, file.hunks.size, (header.newStart - previousEnd).coerceAtLeast(0))
                if (header.oldCount == 0 && header.newCount == 0) closeHunk()
                continue
            }
            when {
                text.startsWith("new file mode") -> file.change = PullRequestDiffFile.Change.Added
                text.startsWith("deleted file mode") -> file.change = PullRequestDiffFile.Change.Deleted
                text.startsWith("rename from ") -> {
                    file.oldPath = unquote(text.removePrefix("rename from "))
                    file.change = PullRequestDiffFile.Change.Renamed
                }
                text.startsWith("rename to ") -> {
                    file.path = unquote(text.removePrefix("rename to "))
                    file.change = PullRequestDiffFile.Change.Renamed
                }
                text.startsWith("Binary files ") || text == "GIT binary patch" -> file.binary = true
                text.startsWith("+++ ") -> {
                    val path = text.drop(4)
                    if (path != "/dev/null") file.path = stripPrefix(unquote(path))
                }
                text.startsWith("--- ") -> if (text.drop(4) == "/dev/null") file.change = PullRequestDiffFile.Change.Added
            }
            if (text == "+++ /dev/null") file.change = PullRequestDiffFile.Change.Deleted
        }
        closeFile()
        return files
    }

    private data class HunkHeader(
        val oldStart: Int,
        val oldCount: Int,
        val newStart: Int,
        val newCount: Int,
        val context: String,
    ) {
        companion object {
            /** `@@ -12,7 +12,9 @@ fn name()` */
            fun parse(text: String): HunkHeader? {
                val body = text.drop(3)
                val close = body.indexOf(" @@").takeIf { it >= 0 } ?: return null
                val ranges = body.substring(0, close).split(' ').filter { it.isNotEmpty() }
                if (ranges.size != 2 || !ranges[0].startsWith("-") || !ranges[1].startsWith("+")) return null
                fun range(part: String): Pair<Int, Int>? {
                    val numbers = part.drop(1).split(',')
                    val start = numbers.first().toIntOrNull() ?: return null
                    val count = if (numbers.size > 1) numbers[1].toIntOrNull() ?: 1 else 1
                    return start to count
                }
                val old = range(ranges[0]) ?: return null
                val new = range(ranges[1]) ?: return null
                return HunkHeader(old.first, old.second, new.first, new.second, body.substring(close + 3).trim())
            }
        }
    }

    /** `a/path b/path`, including C-quoted paths with spaces. */
    internal fun headerPaths(text: String): Pair<String?, String?> {
        val tokens = mutableListOf<String>()
        var index = 0
        while (index < text.length) {
            if (text[index] == ' ') {
                index++
                continue
            }
            if (text[index] == '"') {
                val token = StringBuilder("\"")
                var cursor = index + 1
                while (cursor < text.length) {
                    val character = text[cursor++]
                    token.append(character)
                    if (character == '\\' && cursor < text.length) token.append(text[cursor++])
                    else if (character == '"') break
                }
                tokens += token.toString()
                index = cursor
            } else {
                // Unquoted: split on " b/" so paths containing spaces still separate.
                val split = text.indexOf(" b/", index)
                if (tokens.isEmpty() && split >= 0) {
                    tokens += text.substring(index, split)
                    tokens += text.substring(split + 1)
                    break
                }
                val end = text.indexOf(' ', index).takeIf { it >= 0 } ?: text.length
                tokens += text.substring(index, end)
                index = end
            }
        }
        val paths = tokens.map { stripPrefix(unquote(it)) }
        return paths.getOrNull(0) to paths.getOrNull(1)
    }

    private fun stripPrefix(path: String): String =
        if (path.startsWith("a/") || path.startsWith("b/")) path.drop(2) else path

    /** Undo Git's C quoting (`"caf\303\251.txt"`). */
    internal fun unquote(value: String): String {
        if (value.length < 2 || !value.startsWith("\"") || !value.endsWith("\"")) return value
        val bytes = java.io.ByteArrayOutputStream()
        val source = value.substring(1, value.length - 1).toByteArray()
        var i = 0
        while (i < source.size) {
            val byte = source[i++]
            if (byte != '\\'.code.toByte() || i >= source.size) {
                bytes.write(byte.toInt())
                continue
            }
            val next = source[i++].toInt().toChar()
            when (next) {
                'n' -> bytes.write(10)
                't' -> bytes.write(9)
                'r' -> bytes.write(13)
                '"' -> bytes.write(34)
                '\\' -> bytes.write(92)
                in '0'..'7' -> {
                    var octal = next - '0'
                    repeat(2) {
                        if (i < source.size) octal = octal * 8 + (source[i++].toInt() - '0'.code)
                    }
                    bytes.write(octal and 0xFF)
                }
                else -> bytes.write(next.code)
            }
        }
        return bytes.toString(Charsets.UTF_8.name())
    }
}
