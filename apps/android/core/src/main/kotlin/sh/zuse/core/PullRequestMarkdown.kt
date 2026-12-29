package sh.zuse.core

import java.util.concurrent.ConcurrentHashMap

/** One drawn part of a GitHub comment or description. */
sealed interface PullRequestBlock {
    /** Plain Markdown, with any HTML already turned into it. */
    data class Text(val markdown: String) : PullRequestBlock

    /** A `<details>` section: its title, whether it starts open, and what it folds away. */
    data class Section(val title: String, val open: Boolean, val content: List<PullRequestBlock>) : PullRequestBlock

    /** A quote holding sections or alerts. Quotes of plain text stay Markdown. */
    data class Quote(val content: List<PullRequestBlock>) : PullRequestBlock

    /** A `> [!WARNING]` style callout. */
    data class Alert(val kind: PullRequestAlert, val content: List<PullRequestBlock>) : PullRequestBlock
}

enum class PullRequestAlert { Note, Tip, Important, Warning, Caution }

/**
 * GitHub comment bodies mix Markdown with HTML (bots especially). The native renderer reads Markdown
 * only, so this splits a body into blocks the app can draw, turning the common HTML into its Markdown
 * equivalent and dropping the rest instead of showing raw tags.
 */
object PullRequestMarkdown {
    fun blocks(body: String): List<PullRequestBlock> {
        val text = body.replace("\r\n", "\n").replace(STASH_START, "").replace(STASH_END, "")
        return parse(withoutComments(text.split('\n')), 0)
    }

    /** The first meaningful line, for previews. */
    fun firstLine(body: String): String = firstLine(blocks(body))

    private fun firstLine(blocks: List<PullRequestBlock>): String =
        blocks.firstNotNullOfOrNull { block ->
            when (block) {
                is PullRequestBlock.Text -> block.markdown.lineSequence().map(::plain).firstOrNull { it.isNotEmpty() }
                is PullRequestBlock.Section -> plain(block.title)
                is PullRequestBlock.Quote -> firstLine(block.content)
                is PullRequestBlock.Alert -> firstLine(block.content).ifEmpty { block.kind.name }
            }?.ifEmpty { null }
        } ?: ""

    /** A section's title without its Markdown marks, for a row that is one tap target. */
    fun plainTitle(title: String): String =
        replace("""\[([^\]]*)]\([^)]*\)""", title, "$1").replace("**", "").replace("`", "")

    private fun plain(line: String) = line.trim { it in "#>*_` " || it.isWhitespace() }

    // Blocks

    /** Quotes and sections nested deeper than this read as plain text. */
    private const val MAX_DEPTH = 12

    /** An open code fence. What it holds is left exactly as written. */
    private class Fence(private val marker: Char, private val length: Int) {
        fun closes(line: String): Boolean = line.trim().let { text -> text.length >= length && text.all { it == marker } }

        companion object {
            fun opening(line: String): Fence? {
                if ("```" !in line && "~~~" !in line) return null
                val text = replace("""^\s*(?:(?:[-*+]|\d+[.)])\s+)*""", line, "")
                val first = text.firstOrNull()?.takeIf { it == '`' || it == '~' } ?: return null
                val run = text.takeWhile { it == first }.length
                if (run < 3 || (first == '`' && '`' in text.drop(run))) return null
                return Fence(first, run)
            }
        }
    }

    private class Tag(val range: IntRange, val opens: Boolean)

    /** Lines being read, where a line can be replaced by what is left of it. */
    private class Lines(source: List<String>) {
        private val lines = source.toMutableList()
        var index = 0
        val done get() = index >= lines.size
        var current
            get() = lines[index]
            set(value) { lines[index] = value }
    }

    private fun parse(source: List<String>, depth: Int): List<PullRequestBlock> {
        val lines = Lines(source)
        val blocks = mutableListOf<PullRequestBlock>()
        val ready = mutableListOf<String>()
        val prose = mutableListOf<String>()
        var fence: Fence? = null
        fun flushProse() {
            if (prose.isNotEmpty()) ready += convert(prose)
            prose.clear()
        }
        fun flush() {
            flushProse()
            val text = ready.joinToString("\n")
            ready.clear()
            if (text.isNotBlank()) blocks += PullRequestBlock.Text(trimBlankLines(text))
        }
        while (!lines.done) {
            val line = lines.current
            val open = fence
            if (open != null) {
                ready += line
                if (open.closes(line)) fence = null
                lines.index++
                continue
            }
            fence = Fence.opening(line)
            if (fence != null) {
                flushProse()
                ready += line
                lines.index++
                continue
            }
            if (depth < MAX_DEPTH && isQuoted(line)) {
                val inner = mutableListOf<String>()
                while (!lines.done && isQuoted(lines.current)) {
                    inner += lines.current.trimStart(' ').drop(1).removePrefix(" ")
                    lines.index++
                }
                val alert = alert(inner)
                if (alert != null) {
                    flush()
                    blocks += PullRequestBlock.Alert(alert.first, parse(alert.second, depth + 1))
                    continue
                }
                val content = parse(inner, depth + 1)
                val only = content.singleOrNull()
                if (only is PullRequestBlock.Text) {
                    flushProse()
                    ready += only.markdown.split('\n').map { if (it.isEmpty()) ">" else "> $it" }
                } else if (content.isNotEmpty()) {
                    flush()
                    blocks += PullRequestBlock.Quote(content)
                }
                continue
            }
            val tag = if (depth < MAX_DEPTH) detailsTags(line).firstOrNull() else null
            if (tag == null) {
                prose += line
                lines.index++
                continue
            }
            val before = line.substring(0, tag.range.first)
            // A list marker with nothing but the section after it would leave an empty bullet.
            if (!matches("""^\s*(?:[-*+]|\d+[.)])?\s*$""", before)) prose += before
            lines.current = line.substring(tag.range.last + 1)
            if (!tag.opens) continue
            val (title, content) = section(takeSection(lines), depth + 1)
            flush()
            blocks +=
                if (content.isEmpty()) PullRequestBlock.Text(title)
                else PullRequestBlock.Section(title, matches("""\sopen(?=[\s=>])""", line.substring(tag.range)), content)
        }
        flush()
        return blocks
    }

    private fun isQuoted(line: String): Boolean {
        val indent = line.indexOfFirst { it != ' ' }
        return indent in 0..3 && line[indent] == '>'
    }

    private fun alert(quote: List<String>): Pair<PullRequestAlert, List<String>>? {
        val start = quote.indexOfFirst { it.isNotBlank() }
        if (start < 0) return null
        val label = quote[start].trim()
        val kind = PullRequestAlert.entries.firstOrNull { label.equals("[!${it.name}]", ignoreCase = true) } ?: return null
        return kind to quote.drop(start + 1)
    }

    /**
     * The `<details>` tags of one line, leaving out quoted code and table rows, where a section can't
     * be drawn.
     */
    private fun detailsTags(line: String): List<Tag> {
        if ('<' !in line || isTableRow(line)) return emptyList()
        return expression("""<(/?)details(?=[\s>])[^>]*>""")
            .findAll(maskCode(line))
            .map { Tag(it.range, it.groupValues[1].isEmpty()) }
            .toList()
    }

    /**
     * Reads up to the `</details>` matching a tag that was just opened, leaving `lines` at what follows
     * it. An unclosed section runs to the end.
     */
    private fun takeSection(lines: Lines): List<String> {
        val body = mutableListOf<String>()
        var fence: Fence? = null
        var depth = 1
        while (!lines.done) {
            val line = lines.current
            val open = fence
            if (open != null) {
                if (open.closes(line)) fence = null
            } else {
                fence = Fence.opening(line)
                if (fence == null && !isQuoted(line))
                    for (tag in detailsTags(line)) {
                        depth += if (tag.opens) 1 else -1
                        if (depth == 0) {
                            body += line.substring(0, tag.range.first)
                            lines.current = line.substring(tag.range.last + 1)
                            return body
                        }
                    }
            }
            body += line
            lines.index++
        }
        return body
    }

    private fun section(body: List<String>, depth: Int): Pair<String, List<PullRequestBlock>> {
        // Sections inside a list are indented with it, which would turn their text into code.
        val rest = body.drop(1)
        val indent = rest.filter { it.isNotBlank() }.minOfOrNull { line -> line.takeWhile { it == ' ' }.length } ?: 0
        val lines = body.take(1) + rest.map { it.drop(indent) }
        val text = lines.joinToString("\n")
        val summary =
            expression("""^\s*<summary(?:\s[^>]*)?>([\s\S]*?)</summary\s*>""").find(text)
                ?: return "Details" to parse(lines, depth)
        // Titles are drawn bold already, and aren't headings inside their row.
        var title = replace("""^#{1,6}\s+""", singleLine(convert(summary.groupValues[1].split('\n'))), "")
        val words = title.removeSurrounding("**")
        if ("**" !in words) title = words
        return title.ifEmpty { "Details" } to parse(text.substring(summary.range.last + 1).split('\n'), depth)
    }

    /** Drops `<!-- hidden notes -->`, which bots use to keep their state, except inside code. */
    private fun withoutComments(lines: List<String>): List<String> {
        val output = mutableListOf<String>()
        var fence: Fence? = null
        var fenceQuoted = false
        var hidden = false
        for (line in lines) {
            if (!hidden) {
                val quoted = isQuoted(line)
                val text = if (quoted) line.trimStart('>', ' ') else line
                val open = fence
                if (open != null && (quoted || !fenceQuoted)) {
                    output += line
                    if (open.closes(text)) fence = null
                    continue
                }
                fence = Fence.opening(text)
                fenceQuoted = quoted
                if (fence != null) {
                    output += line
                    continue
                }
            }
            val startedHidden = hidden
            val kept = StringBuilder()
            var rest = line
            while (true) {
                if (hidden) {
                    val end = rest.indexOf("-->")
                    if (end < 0) break
                    rest = rest.substring(end + 3)
                    hidden = false
                } else {
                    val start = if ("<!--" in rest) maskCode(rest).indexOf("<!--") else -1
                    if (start < 0) {
                        kept.append(rest)
                        break
                    }
                    kept.append(rest, 0, start)
                    rest = rest.substring(start + 4)
                    hidden = true
                }
            }
            if (!startedHidden || kept.isNotBlank()) output += kept.toString()
        }
        return output
    }

    // HTML in prose

    private const val STASH_START = "\uE000"
    private const val STASH_END = "\uE001"
    private const val UNCHECKED = "☐"
    // Drawn as text, not as an emoji.
    private const val CHECKED = "☑\uFE0E"

    private const val BLOCK_TAGS =
        "address|article|aside|blockquote|center|dd|details|div|dl|dt|figcaption|figure|footer|header" +
            "|main|nav|ol|p|section|summary|table|tbody|tfoot|thead|tr|ul"
    private const val OTHER_TAGS =
        "a|abbr|b|big|caption|cite|code|col|colgroup|del|dfn|em|font|g-emoji|h[1-6]|i|img|ins|kbd|li" +
            "|mark|picture|pre|q|rp|rt|ruby|s|samp|small|source|span|strike|strong|sub|sup|td|th|time" +
            "|tt|u|var|video|wbr"

    private fun convert(lines: List<String>): String {
        // Inline code is kept aside so the tags it quotes stay readable.
        val stash = mutableListOf<String>()
        fun restore(text: String): String =
            if (STASH_START !in text) text
            else replace("$STASH_START(\\d+)$STASH_END", text) { stash[it.groupValues[1].toInt()] }
        fun keep(code: String): String {
            stash += restore(code)
            return "$STASH_START${stash.size - 1}$STASH_END"
        }
        var insideHtml = false
        var text =
            lines.joinToString("\n") { line ->
                // A line break would end the table.
                if (isTableRow(line))
                    return@joinToString if ('<' !in line) line
                    else replace("""\s*(?:<br\s*/?>|</?(?:$BLOCK_TAGS|li|hr|h[1-6])(?=[\s/>])[^>]*>)\s*""", line, " ")
                val trimmed = line.trim()
                if (trimmed.isEmpty()) insideHtml = false
                else if (!insideHtml && trimmed.startsWith('<'))
                    insideHtml = matches("""^</?(?:$BLOCK_TAGS|li|h[1-6])(?=[\s/>])""", trimmed)
                // Indentation of nested HTML is layout, not a code block.
                if (insideHtml) trimmed else line
            }
        if ('`' in text) text = replace(CODE_SPAN, text) { keep(it.value) }
        if ('<' in text) text = withoutTags(text, ::keep)
        if ("[ ]" in text || "[x]" in text || "[X]" in text) text = withCheckboxes(text)
        text = decode(text)
        text = replace("""(?<=\S) {2,}(?=\S)""", text, " ")
        text = replace("""(?m)^[ \t]+$""", text, "")
        text = replace("""\n{3,}""", text, "\n\n")
        return restore(text)
    }

    private fun withoutTags(source: String, keep: (String) -> String): String {
        var text = source
        text = replace("""<(code|kbd|samp|tt)(?:\s[^>]*)?>([\s\S]*?)</\1\s*>""", text) {
            val code = decode(singleLine(replace("""</?[a-z][^>]*>""", it.groupValues[2], "")))
            if (code.isEmpty()) "" else keep(if ('`' in code) "`` $code ``" else "`$code`")
        }
        // Images keep their description; small ones are icons beside a label that says the same.
        text = replace("""<img\s[^>]*>""", text) {
            val width = attribute("width", it.value)?.takeWhile(Char::isDigit)?.toIntOrNull()
            if (width != null && width <= 24) "" else attribute("alt", it.value).orEmpty()
        }
        text = replace("""</?(?:picture|source|video)(?=[\s/>])[^>]*>""", text, "")
        text = replace("""<a\s[^>]*>([\s\S]*?)</a\s*>""", text) {
            val label = singleLine(it.groupValues[1])
            val link = attribute("href", it.value)
            when {
                link == null || label.isEmpty() -> label
                link.any { c -> c in "() " } -> "[$label](<$link>)"
                else -> "[$label]($link)"
            }
        }
        for ((tags, mark) in listOf("b|strong" to "**", "i|em" to "*", "s|strike|del" to "~~"))
            text = replace("""<($tags)(?:\s[^>]*)?>([\s\S]*?)</\1\s*>""", text) {
                val inner = it.groupValues[2]
                val words = inner.trim()
                // Markdown only reads the marks when they touch the words.
                if (words.isEmpty() || "\n\n" in words) inner
                else inner.takeWhile(Char::isWhitespace) + mark + words + mark + inner.takeLastWhile(Char::isWhitespace)
            }
        text = replace("""<h([1-6])(?:\s[^>]*)?>([\s\S]*?)</h\1\s*>""", text) {
            val title = singleLine(it.groupValues[2])
            if (title.isEmpty()) "" else "\n\n${"#".repeat(it.groupValues[1].toInt())} $title\n\n"
        }
        text = replace("""<dt(?:\s[^>]*)?>([\s\S]*?)</dt\s*>""", text) {
            val term = singleLine(it.groupValues[1])
            if (term.isEmpty() || "**" in term) "\n\n$term\n\n" else "\n\n**$term**\n\n"
        }
        text = replace("""[ \t]*<br\s*/?>[ \t]*\n?""", text, "  \n")
        text = replace("""[ \t]*<hr(?:\s[^>]*)?/?>[ \t]*""", text, "\n\n---\n\n")
        text = replace("""[ \t]*\n?[ \t]*<li(?:\s[^>]*)?>\s*""", text, "\n- ")
        text = replace("""[ \t]*</?(?:$BLOCK_TAGS)(?=[\s/>])[^>]*>[ \t]*""", text, "\n\n")
        text = replace("""</t[dh]\s*>""", text, " ")
        return replace("""</?(?:$OTHER_TAGS)(?=[\s/>])[^>]*>""", text, "")
    }

    /**
     * The renderer has no checkboxes, so they are drawn as characters. A task at the start of a line
     * takes its box instead of a bullet, as on GitHub; an indented one stays in its list.
     */
    private fun withCheckboxes(text: String): String {
        val output = mutableListOf<String>()
        var afterTask = false
        fun box(match: MatchResult, group: Int) = if (match.groupValues[group] == " ") UNCHECKED else CHECKED
        for (line in text.split('\n')) {
            val nested =
                replace("""^([ \t]+(?:[-*+]|\d+[.)])[ \t]+)\[([ x])](?=\s)""", line) { it.groupValues[1] + box(it, 2) }
            val task =
                replace("""^(?:[-*+]|\d+[.)])[ \t]+\[([ x])][ \t]+(.*?)[ \t]*$""", line) { "${box(it, 1)} ${it.groupValues[2]}  " }
            val isTask = task != line
            val continues = line.firstOrNull()?.isWhitespace() ?: true
            // Tasks share a paragraph, one to a line, apart from the text around them.
            if (isTask != afterTask && !(afterTask && continues) && !output.lastOrNull().isNullOrEmpty()) output += ""
            output += if (isTask) task else nested
            afterTask = isTask || (afterTask && continues && line.isNotEmpty())
        }
        return output.joinToString("\n")
    }

    private fun isTableRow(line: String) = line.firstOrNull { !it.isWhitespace() } == '|'

    private fun singleLine(text: String) = replace("""\s+""", text, " ").trim()

    private fun trimBlankLines(text: String) = text.trimEnd().lines().dropWhile { it.isBlank() }.joinToString("\n")

    private fun decode(text: String): String {
        if ('&' !in text) return text
        return listOf(
                "&nbsp;" to " ", "&lt;" to "<", "&gt;" to ">", "&quot;" to "\"", "&#39;" to "'", "&apos;" to "'", "&amp;" to "&",
            )
            .fold(text) { result, (entity, character) -> result.replace(entity, character) }
    }

    private fun attribute(name: String, tag: String): String? =
        expression("""\s$name\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+))""").find(tag)?.let { match ->
            (1..3).firstNotNullOfOrNull { match.groups[it]?.value }
        }

    // Matching

    private const val CODE_SPAN = """(?<!`)(`+)(?!`)[^\n]*?[^`\n]\1(?!`)"""

    /** The line with its inline code blanked out, at the same offsets. */
    private fun maskCode(line: String): String =
        if ('`' !in line) line else replace(CODE_SPAN, line) { "x".repeat(it.value.length) }

    private val expressions = ConcurrentHashMap<String, Regex>()

    private fun expression(pattern: String) =
        expressions.getOrPut(pattern) { Regex(pattern, RegexOption.IGNORE_CASE) }

    private fun matches(pattern: String, text: String) = expression(pattern).containsMatchIn(text)

    private fun replace(pattern: String, text: String, with: String) = expression(pattern).replace(text, with)

    private fun replace(pattern: String, text: String, transform: (MatchResult) -> CharSequence) =
        expression(pattern).replace(text, transform)
}
