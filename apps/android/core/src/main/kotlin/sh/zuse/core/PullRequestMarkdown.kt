package sh.zuse.core

/**
 * GitHub comment bodies mix Markdown with HTML (bots especially). The native renderer reads Markdown
 * only, so this turns the common HTML into its Markdown equivalent and drops the rest instead of
 * showing raw tags.
 */
object PullRequestMarkdown {
    fun clean(body: String): String {
        // Code blocks are left exactly as written; only prose between them is converted.
        val output = mutableListOf<String>()
        val prose = mutableListOf<String>()
        var fence: String? = null
        fun flush() {
            convert(prose.joinToString("\n")).takeIf { it.isNotEmpty() }?.let(output::add)
            prose.clear()
        }
        for (line in body.replace("\r\n", "\n").split('\n')) {
            val trimmed = line.trim()
            val open = fence
            if (open != null) {
                output += line
                if (trimmed.startsWith(open)) fence = null
            } else if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
                flush()
                output += line
                fence = trimmed.take(3)
            } else prose += line
        }
        flush()
        return output.joinToString("\n").replace(Regex("\n{3,}"), "\n\n").trim()
    }

    private val ignoreCase = setOf(RegexOption.IGNORE_CASE)

    private fun convert(prose: String): String {
        var text = prose
        fun replace(pattern: String, with: String, options: Set<RegexOption> = ignoreCase) {
            text = Regex(pattern, options).replace(text, with)
        }
        // Hidden notes and machine state.
        replace("<!--[\\s\\S]*?-->", "", emptySet())
        // Collapsible sections read as a bold heading followed by their content.
        replace("<summary[^>]*>\\s*([\\s\\S]*?)\\s*</summary>", "\n**$1**\n\n")
        replace("</?details[^>]*>", "\n")
        replace("<br\\s*/?>", "\n")
        // Links keep their text and target; images keep their description.
        replace("<a\\s[^>]*href\\s*=\\s*\"([^\"]+)\"[^>]*>([\\s\\S]*?)</a>", "[$2]($1)")
        replace("<img\\s[^>]*alt\\s*=\\s*\"([^\"]+)\"[^>]*/?>", "$1")
        replace("</?(b|strong)>", "**")
        replace("</?(i|em)>", "_")
        replace("</?code>", "`")
        replace("<h([1-6])[^>]*>([\\s\\S]*?)</h\\1>", "\n**$2**\n")
        replace(
            "</?(p|div|span|sub|sup|picture|source|table|thead|tbody|tr|td|th|blockquote|hr|img|kbd|g-emoji|ul|ol|li)[^>]*>",
            "",
        )
        // GitHub alerts: `> [!WARNING]` becomes a bold label inside the quote.
        replace(
            "^(\\s*>\\s*)\\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\\]\\s*$",
            "$1**$2**\\\\",
            setOf(RegexOption.MULTILINE),
        )
        for ((upper, title) in
            listOf("NOTE" to "Note", "TIP" to "Tip", "IMPORTANT" to "Important", "WARNING" to "Warning", "CAUTION" to "Caution"))
            text = text.replace("**$upper**", "**$title**")
        for ((entity, character) in
            listOf("&nbsp;" to " ", "&lt;" to "<", "&gt;" to ">", "&quot;" to "\"", "&#39;" to "'", "&amp;" to "&"))
            text = text.replace(entity, character)
        return text.trim('\n')
    }

    /** The first meaningful line, for previews. */
    fun firstLine(body: String): String =
        clean(body).split('\n').map { it.trim { c -> c in "#>*_` " || c.isWhitespace() } }.firstOrNull { it.isNotEmpty() }
            ?: ""
}
