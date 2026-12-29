package sh.zuse.core

/**
 * One drawn part of a Markdown reply: prose, a code block, a diagram, or a file the agent cited
 * ([citation], whose [content] is the file's path), a picture ([picture] is what it shows, and
 * [content] where it is) or a web page it made ([page], whose [content] is the file's path).
 */
data class MarkdownBlock(
    val diagram: Boolean,
    val content: String,
    val language: String? = null,
    val citation: Boolean = false,
    val picture: String? = null,
    val page: Boolean = false,
) {
    /** Drawn by itself, not as text. */
    private val standsAlone: Boolean
        get() = citation || picture != null || page

    /** Whether the picture is on the web rather than a file on the chat's computer. */
    val isRemote: Boolean
        get() = content.startsWith("http://", ignoreCase = true) || content.startsWith("https://", ignoreCase = true)

    /** Prose that opens with a heading, which stands further from what is above it. */
    val startsWithHeading: Boolean
        get() = !diagram && !standsAlone && language == null && content.startsWith("#")

    companion object {
        /**
         * Complete top-level fences become native code/diagram surfaces; partial streams stay text.
         * File citations become their own blocks, and long prose is split into sections that read
         * the same drawn one after another, so a reply being written only redraws its last part.
         */
        fun parse(markdown: String): List<MarkdownBlock> =
            fences(markdown).flatMap { block ->
                if (block.diagram || block.language != null) listOf(block)
                else
                    splitCitations(block.content).flatMap { part ->
                        if (part.standsAlone) listOf(part)
                        else sections(part.content).map { MarkdownBlock(false, it) }
                    }
            }

        private fun fences(markdown: String): List<MarkdownBlock> {
            val blocks = ArrayList<MarkdownBlock>()
            val text = ArrayList<String>()
            val fence = ArrayList<String>()
            var character: Char? = null
            var length = 0
            var language = ""
            fun flushText() {
                val content = text.joinToString("\n")
                if (content.isNotBlank()) blocks.add(MarkdownBlock(false, content))
                text.clear()
            }
            for (line in markdown.split('\n')) {
                val trimmed = line.trimStart(' ')
                val indent = line.length - trimmed.length
                val first = trimmed.firstOrNull()
                val count = trimmed.takeWhile { it == first }.length
                if (character != null) {
                    if (
                        indent <= 3 &&
                            first == character &&
                            count >= length &&
                            trimmed.drop(count).isBlank()
                    ) {
                        flushText()
                        blocks.add(
                            MarkdownBlock(
                                language == "mermaid",
                                fence.drop(1).joinToString("\n"),
                                language.ifEmpty { "code" },
                            )
                        )
                        fence.clear()
                        character = null
                    } else fence.add(line)
                } else if (indent <= 3 && first in listOf('`', '~') && count >= 3) {
                    character = first
                    length = count
                    language =
                        trimmed.drop(count).trim().takeWhile { !it.isWhitespace() }.lowercase()
                    fence.add(line)
                } else text.add(line)
            }
            if (fence.isNotEmpty()) text.addAll(fence)
            flushText()
            return blocks
        }

        private const val CITATION = ":codex-file-citation{"
        private const val PAGE = "\uE200visualize\uE202"

        private class Fence(val character: Char, val length: Int, val quotes: Int, val listIndent: Int)

        /** Splits directives only in prose. Code fences and matching inline backtick runs stay literal. */
        internal fun splitCitations(source: String): List<MarkdownBlock> {
            if (!source.contains(CITATION) && !source.contains("![") && !source.contains(PAGE)) return listOf(MarkdownBlock(false, source))
            val chars = source
            val result = ArrayList<MarkdownBlock>()
            var start = 0
            var index = 0
            var fence: Fence? = null
            fun escaped(position: Int): Boolean {
                var previous = position
                while (previous > 0 && chars[previous - 1] == '\\') previous -= 1
                return (position - previous) % 2 == 1
            }
            fun emit(end: Int) {
                if (end > start) {
                    val text = chars.substring(start, end)
                    if (text.isNotBlank()) result.add(MarkdownBlock(false, text))
                }
            }
            while (index < chars.length) {
                if (index == 0 || chars[index - 1] == '\n') {
                    val lineEnd = chars.indexOf('\n', index).let { if (it < 0) chars.length else it }
                    var marker = index
                    var quotes = 0
                    var indented = false
                    var listIndent = 0
                    // Strip quote/list containers only to recognize code boundaries.
                    while (marker < lineEnd) {
                        var columns = 0
                        while (marker < lineEnd && (chars[marker] == ' ' || chars[marker] == '\t')) {
                            columns += if (chars[marker] == '\t') 4 - columns % 4 else 1
                            marker += 1
                        }
                        val active = fence
                        if (
                            columns >= 4 &&
                                !(active != null &&
                                    active.listIndent > 0 &&
                                    columns <= active.listIndent + 3)
                        ) {
                            indented = true
                            break
                        }
                        if (marker < lineEnd && chars[marker] == '>') {
                            quotes += 1
                            marker += 1
                            if (marker < lineEnd && chars[marker] == ' ') marker += 1
                            continue
                        }
                        var listEnd = marker
                        if (marker < lineEnd && chars[marker] in "-+*") {
                            listEnd += 1
                        } else {
                            while (listEnd < lineEnd && chars[listEnd].isDigit()) listEnd += 1
                            listEnd =
                                if (
                                    listEnd == marker ||
                                        listEnd - marker > 9 ||
                                        listEnd >= lineEnd ||
                                        (chars[listEnd] != '.' && chars[listEnd] != ')')
                                )
                                    marker
                                else listEnd + 1
                        }
                        if (
                            listEnd > marker &&
                                listEnd < lineEnd &&
                                (chars[listEnd] == ' ' || chars[listEnd] == '\t')
                        ) {
                            listIndent += columns + listEnd - marker + 1
                            marker = listEnd + 1
                            continue
                        }
                        break
                    }
                    fence?.let { if (quotes < it.quotes) fence = null }
                    if (indented) {
                        index = lineEnd
                        continue
                    }
                    if (marker < lineEnd && (chars[marker] == '`' || chars[marker] == '~')) {
                        var end = marker
                        while (end < lineEnd && chars[end] == chars[marker]) end += 1
                        val active = fence
                        if (active != null) {
                            if (
                                chars[marker] == active.character &&
                                    end - marker >= active.length &&
                                    chars.substring(end, lineEnd).isBlank()
                            )
                                fence = null
                        } else if (end - marker >= 3) {
                            fence = Fence(chars[marker], end - marker, quotes, listIndent)
                        }
                        if (fence != null || end - marker >= 3) {
                            index = lineEnd
                            continue
                        }
                    }
                }
                if (fence != null) {
                    index += 1
                    continue
                }
                if (chars[index] == '`' && !escaped(index)) {
                    var end = index
                    while (end < chars.length && chars[end] == '`') end += 1
                    var closing = end
                    var matched = false
                    while (closing < chars.length) {
                        if (chars[closing] != '`') {
                            closing += 1
                            continue
                        }
                        var runEnd = closing
                        while (runEnd < chars.length && chars[runEnd] == '`') runEnd += 1
                        if (runEnd - closing == end - index) {
                            index = runEnd
                            matched = true
                            break
                        }
                        closing = runEnd
                    }
                    if (!matched) index = end
                    continue
                }
                val citation =
                    if (!escaped(index) && chars.startsWith(CITATION, index))
                        citation(chars, index + CITATION.length)
                    else null
                val found =
                    citation?.let { MarkdownBlock(false, it.first, citation = true) to it.second }
                        ?: if (escaped(index)) null else picture(chars, index) ?: page(chars, index)
                if (found != null) {
                    emit(index)
                    result.add(found.first)
                    index = found.second
                    start = index
                } else index += 1
            }
            emit(chars.length)
            return result
        }

        /** `![what it shows](where "title")`. One inside a link or a table stays text. */
        private fun picture(chars: String, from: Int): Pair<MarkdownBlock, Int>? {
            if (!chars.startsWith("![", from) || (from > 0 && chars[from - 1] == '[')) return null
            val line = chars.substring(chars.lastIndexOf('\n', from) + 1, from).trimStart()
            if (line.startsWith("|")) return null
            val end = chars.indexOf('\n', from).let { if (it < 0) chars.length else it }
            val close = chars.indexOf("](", from + 2).takeIf { it in 0 until end } ?: return null
            var index = close + 2
            val angled = index < end && chars[index] == '<'
            if (angled) index += 1
            val start = index
            var depth = 0
            while (index < end) {
                val character = chars[index]
                if (angled) {
                    if (character == '>') break
                } else if (character == '(') depth += 1
                else if (character == ')') {
                    if (depth == 0) break
                    depth -= 1
                } else if (character == ' ') break
                index += 1
            }
            val source = chars.substring(start, index)
            if (angled) index += 1
            // A title may follow; nothing shows it on a phone.
            val rest = chars.substring(minOf(index, end), end)
            val title = Regex("""^\s*(?:"[^"]*"|'[^']*')?\s*\)""").find(rest) ?: return null
            if (source.isEmpty() || source.startsWith("data:", ignoreCase = true) || source.any(Char::isISOControl)) return null
            val remote = source.startsWith("http://", ignoreCase = true) || source.startsWith("https://", ignoreCase = true)
            val path = if (remote) source else decoded(source.removePrefix("file://"))
            return MarkdownBlock(false, path, picture = chars.substring(from + 2, close).trim()) to index + title.value.length
        }

        /** A path as Markdown writes it: `%20` for a space. */
        private fun decoded(path: String): String =
            if ('%' !in path) path
            else runCatching { java.net.URLDecoder.decode(path.replace("+", "%2B"), "UTF-8") }.getOrDefault(path)

        /** A web page an agent drew, on a line of its own; the same words elsewhere stay text. */
        private fun page(chars: String, from: Int): Pair<MarkdownBlock, Int>? {
            if (!chars.startsWith(PAGE, from)) return null
            val close = chars.indexOf('\uE201', from).takeIf { it >= 0 } ?: return null
            val before = chars.substring(chars.lastIndexOf('\n', from) + 1, from)
            val after = chars.substring(close + 1).substringBefore('\n')
            if (before.isNotBlank() || after.isNotBlank()) return null
            val path =
                runCatching { WireJson.parseToJsonElement(chars.substring(from + PAGE.length, close)).text("path") }.getOrNull()
                    ?: return null
            val html = path.endsWith(".html", ignoreCase = true) || path.endsWith(".htm", ignoreCase = true)
            if (!path.startsWith("/") || !html || path.any { it.isISOControl() || it == '\\' }) return null
            return MarkdownBlock(false, path, page = true) to close + 1
        }

        private fun citation(chars: String, from: Int): Pair<String, Int>? {
            var index = from
            val attributes = HashMap<String, String>()
            fun spaces() {
                while (index < chars.length && chars[index].isWhitespace()) index += 1
            }
            while (index < chars.length) {
                spaces()
                if (index < chars.length && chars[index] == '}') {
                    val path = attributes["path"] ?: return null
                    if (path.isBlank() || path.any { it.isISOControl() }) return null
                    return path to index + 1
                }
                val keyStart = index
                while (index < chars.length && chars[index].isLetter()) index += 1
                val key = chars.substring(keyStart, index)
                if (key !in setOf("path", "purpose") || key in attributes) return null
                spaces()
                if (index >= chars.length || chars[index] != '=') return null
                index += 1
                spaces()
                if (index >= chars.length || chars[index] != '"') return null
                index += 1
                val value = StringBuilder()
                while (index < chars.length && chars[index] != '"') {
                    if (chars[index] == '\\') {
                        index += 1
                        if (index >= chars.length || (chars[index] != '\\' && chars[index] != '"'))
                            return null
                    }
                    value.append(chars[index])
                    index += 1
                }
                if (index >= chars.length) return null
                index += 1
                attributes[key] = value.toString()
                if (index >= chars.length || !(chars[index].isWhitespace() || chars[index] == '}'))
                    return null
            }
            return null
        }

        /** The last blocks, with about [size] characters in them. */
        fun tail(blocks: List<MarkdownBlock>, size: Int): List<MarkdownBlock> {
            var start = blocks.size
            var shown = 0
            while (start > 0 && (start == blocks.size || shown < size)) {
                start -= 1
                shown += blocks[start].content.toByteArray(Charsets.UTF_8).size
            }
            return blocks.subList(start, blocks.size)
        }

        /**
         * Prose in parts that read the same drawn one after another. Code, tables, quotes and rules
         * stand alone. Long text is split again before a paragraph or heading, never inside a list.
         */
        fun sections(text: String, size: Int = 900): List<String> {
            val all = text.split('\n')
            val sections = ArrayList<String>()
            val lines = ArrayList<String>()
            var length = 0
            var fence: String? = null
            var math = false
            // A table, quote or rule: alone until the blank line after it.
            var alone = false
            fun blank(line: String?) = line?.isBlank() ?: true
            fun close() {
                while (lines.isNotEmpty() && blank(lines.last())) lines.removeAt(lines.lastIndex)
                while (lines.isNotEmpty() && blank(lines.first())) lines.removeAt(0)
                if (lines.isNotEmpty()) sections.add(lines.joinToString("\n"))
                lines.clear()
                length = 0
                alone = false
            }
            for ((index, line) in all.withIndex()) {
                val content = line.trimStart(' ', '\t')
                val opensFence = content.startsWith("```") || content.startsWith("~~~")
                val open = fence
                if (open != null) {
                    lines.add(line)
                    val marks = content.takeWhile { it == open.first() }
                    // Only as many marks again, alone on their line, end a code block.
                    if (marks.startsWith(open) && blank(content.drop(marks.length))) {
                        fence = null
                        if (alone) close()
                    }
                    continue
                }
                // A link defined anywhere is used anywhere.
                if (content.startsWith("[") && content.contains("]:")) return listOf(text)
                val afterBlank = blank(lines.lastOrNull())
                if (opensFence) {
                    fence = content.takeWhile { it == content.first() }
                    // Indented, it belongs to a list.
                    if (!math && content.length == line.length) {
                        close()
                        alone = true
                    }
                } else if (content.startsWith("$$") && !content.drop(2).contains("$$")) {
                    math = !math
                } else if (!math && alone) {
                    if (blank(line)) close()
                } else if (
                    !math && afterBlank && standsAlone(line, all.getOrElse(index + 1) { "" })
                ) {
                    close()
                    alone = true
                } else if (!math && afterBlank && length >= size && startsParagraph(line)) {
                    close()
                }
                lines.add(line)
                length += line.toByteArray(Charsets.UTF_8).size + 1
            }
            close()
            return sections
        }

        private fun standsAlone(line: String, next: String): Boolean {
            val first = line.firstOrNull() ?: return false
            if (first.isWhitespace()) return false
            if (first == '>') return true
            if (first in "-*_" && line.length >= 3 && line.all { it == first }) return true
            return '|' in line && '|' in next && '-' in next && next.all { it in "|-: \t" }
        }

        private fun startsParagraph(line: String): Boolean {
            val first = line.firstOrNull()
            if (first == null || first.isWhitespace() || first in "-*+>|[<$")
                // Bold opens a paragraph; a star and a space opens a list.
                return line.startsWith("**")
            val rest = line.dropWhile { it.isDigit() }
            return rest.length == line.length || !(rest.isEmpty() || rest.first() in ".)")
        }
    }
}
