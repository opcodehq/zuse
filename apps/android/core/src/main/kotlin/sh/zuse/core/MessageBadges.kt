package sh.zuse.core

import kotlinx.serialization.json.JsonElement

/**
 * Something a message carries for the agent, shown as a pill above the words instead of in them: a
 * pull request's brief, a quoted reply, comments on a diff. The formats are
 * crates/ui/src/context_items.rs and crates/ui/src/comments.rs, and the cases both phones are held to
 * crates/protocol/fixtures/messages/message-badges.json.
 */
data class MessageBadge(
    val kind: Kind,
    val label: String,
    /** Markdown, for a closer look. */
    val body: String,
) {
    enum class Kind { PullRequest, Context, Comments }

    companion object {
        /** The words of a message, and what it carried beside them. */
        fun split(message: String): Pair<String, List<MessageBadge>> {
            var rest = message
            val badges = mutableListOf<MessageBadge>()
            while (true) {
                val (badge, after) = context(rest) ?: break
                badges += badge
                rest = after
            }
            val (words, comments) = comments(rest) ?: return rest to badges
            return words to badges + comments
        }

        private const val OPEN = "<context label=\""
        private const val OPENED = "\">\n"
        private const val CLOSE = "</context>"

        /** Takes one block off the front. One quoted further on is part of the message. */
        private fun context(text: String): Pair<MessageBadge, String>? {
            if (!text.startsWith(OPEN)) return null
            val end = text.indexOf(OPENED, OPEN.length)
            if (end < 0) return null
            val tag = text.substring(OPEN.length, end)
            if ('"' in tag || '\n' in tag) return null
            val block = text.substring(end + OPENED.length)
            // The body's own closing tags were escaped, so the first on its own line ends the block.
            val at = if (block.startsWith(CLOSE)) 0 else block.indexOf("\n$CLOSE").also { if (it < 0) return null }
            val body = block.substring(0, at).replace("<\\/context>", CLOSE)
            var rest = block.substring(at).removePrefix("\n").removePrefix(CLOSE)
            if (rest.isNotEmpty()) {
                if (!rest.startsWith("\n\n")) return null
                rest = rest.substring(2)
            }
            val label = tag.replace("&quot;", "\"").replace("&amp;", "&")
            return MessageBadge(if (label.startsWith("PR #")) Kind.PullRequest else Kind.Context, label, lines(body)) to rest
        }

        /** Briefs are written line by line, which Markdown would run together. */
        private fun lines(body: String): String {
            var fenced = false
            val lines = body.split('\n')
            return lines
                .mapIndexed { index, line ->
                    val start = line.trimStart()
                    val fence = start.startsWith("```") || start.startsWith("~~~")
                    if (fence) fenced = !fenced
                    val continues = !lines.getOrNull(index + 1).isNullOrBlank()
                    if (!fenced && !fence && start.isNotEmpty() && continues) "$line  " else line
                }
                .joinToString("\n")
        }

        private val commentHeaders =
            listOf(
                "\n\nComments on the diff (each cites the file and line it belongs to; L = line number in the original file, R = in the changed file):\n",
                "\n\nReview comments (each cites the workspace file and line it belongs to):\n",
            )
        private val comment = Regex("""^(.*?:(\d+))(?: \([LR]\))?: (.*)$""")

        /** Comments end a message, one bullet each. Anything else after the header is the message's own. */
        private fun comments(text: String): Pair<String, MessageBadge>? {
            val (at, header) = commentHeaders.map { text.lastIndexOf(it) to it }.maxBy { it.first }
            if (at < 0) return null
            val comments = mutableListOf<Pair<String, String>>()
            for (line in text.substring(at + header.length).removeSuffix("\n").split('\n')) {
                if (line.startsWith("- "))
                    comment.find(line.substring(2))?.let { comments += it.groupValues[1] to it.groupValues[3] }
                else if (!line.startsWith("  ")) return null
                else comments.removeLastOrNull()?.let { (place, body) -> comments += place to "$body\n${line.substring(2)}" }
            }
            if (comments.isEmpty()) return null
            val body = comments.joinToString("\n\n---\n\n") { (place, words) -> "`$place`\n\n${lines(words)}" }
            val label = if (comments.size == 1) "1 comment" else "${comments.size} comments"
            return text.substring(0, at) to MessageBadge(Kind.Comments, label, body)
        }
    }
}

/**
 * Where a message came from when nobody typed it into Zuse: activity on a pull request, or a request
 * in Slack. The stored text is the agent's; [text] is what people read. The rules are `MessageSource`
 * in crates/protocol/src/chat_bridges.rs.
 */
data class MessageOrigin(
    val service: Service,
    val label: String,
    val text: String,
    /** The activity on GitHub. */
    val url: String? = null,
) {
    enum class Service { GitHub, Slack }

    companion object {
        fun of(source: JsonElement): MessageOrigin? {
            val text = source.text("text") ?: return null
            val author = source.text("author")
            return when (source.text("_tag")) {
                "github" -> {
                    val place = "${source.text("repository") ?: return null}#${source.text("number") ?: return null}"
                    MessageOrigin(Service.GitHub, if (author == null) place else "$author on $place", text, source.text("url"))
                }
                "slack" -> {
                    val channel = source.text("channel")?.let { "#$it" }
                    val label = if (author != null && channel != null) "$author in $channel" else author ?: channel ?: "Slack"
                    MessageOrigin(Service.Slack, label, text)
                }
                else -> null
            }
        }
    }
}
