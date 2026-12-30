package sh.zuse.core

import java.time.Instant
import kotlinx.serialization.json.*

/** A file a message carries: an upload on a legacy host, a host path on a Rust host. */
data class TimelineAttachment(val id: String, val name: String, val mimeType: String) {
    val isImage: Boolean
        get() = mimeType.startsWith("image/")

    /** The reference attachments open with. */
    val reference: JsonObject
        get() = obj("id" to id.json(), "mimeType" to mimeType.json(), "originalName" to name.json())

    companion object {
        /** The picture in an `image` message. */
        fun of(message: Message): TimelineAttachment? {
            val path = message.content.text("path") ?: return null
            return TimelineAttachment(
                path,
                message.content.text("name") ?: path.substringAfterLast('/'),
                message.content.text("mimeType") ?: mimeType(path),
            )
        }

        fun mimeType(path: String): String =
            when (path.substringAfterLast('/').substringAfterLast('.', "").lowercase()) {
                "png" -> "image/png"
                "jpg",
                "jpeg" -> "image/jpeg"
                "gif" -> "image/gif"
                "heic" -> "image/heic"
                "webp" -> "image/webp"
                "pdf" -> "application/pdf"
                "md",
                "txt",
                "log" -> "text/plain"
                "json" -> "application/json"
                else -> "application/octet-stream"
            }

        private const val TRAILER = "\n\nattached images (local files"
        private val transport =
            setOf(
                "See the attached image(s).",
                "See the attached file(s).",
                "Please review the attached files.",
            )
        private val uploadPrefix = Regex("^[0-9a-fA-F]{8}-")

        /**
         * Rust hosts list uploads after the prompt; the desktop hides that trailer the same way.
         * Returns the prompt without it and the files it named.
         */
        fun split(text: String): Pair<String, List<TimelineAttachment>> {
            val start = text.lastIndexOf(TRAILER, ignoreCase = true)
            if (start < 0) return text to emptyList()
            val lines = text.substring(start + 2).split('\n').filter { it.isNotEmpty() }
            val header = lines.firstOrNull() ?: return text to emptyList()
            if (!header.trim().endsWith("):")) return text to emptyList()
            val found = mutableListOf<TimelineAttachment>()
            for (line in lines.drop(1)) {
                val trimmed = line.trim()
                if (trimmed.isEmpty()) continue
                if (!trimmed.startsWith("- ")) return text to emptyList()
                val path = trimmed.removePrefix("- ").trim()
                if (path.isEmpty()) return text to emptyList()
                // Uploads are stored as `<8 hex>-name`.
                val name = path.substringAfterLast('/').replace(uploadPrefix, "")
                found += TimelineAttachment(path, name, mimeType(path))
            }
            if (found.isEmpty()) return text to emptyList()
            val body = text.substring(0, start).trim()
            return (if (body in transport) "" else body) to found
        }
    }
}

/** What you sent: the words and the files that went with them. */
data class TimelineUserText(
    val text: String,
    val attachments: List<TimelineAttachment>,
    /** Who sent it, when that was an Intern, its thread or another chat. */
    val sender: String? = null,
    /** Set for an activity notice: the one line that shows instead of the message. */
    val report: String? = null,
    /** The sender's own chat. */
    val senderChatId: String? = null,
    /** Set when it came from GitHub or Slack. */
    val origin: MessageOrigin? = null,
    /** What it carries for the agent beside its words. */
    val badges: List<MessageBadge> = emptyList(),
)

/** One file a settled turn changed, with its line counts. */
data class TurnChange(val path: String, val additions: Int, val deletions: Int)

/** What closes a settled turn: how long it took, the files it changed and the reply to copy. */
data class TurnFooter(
    val id: String,
    /** The reply, for copy and share; empty when the turn only worked. */
    val text: String,
    val durationMs: Long?,
    /** When the turn finished, in milliseconds since 1970. */
    val finishedAt: Long?,
    /** Files the turn changed, merged per path in the order they were first touched. */
    val changes: List<TurnChange>,
) {
    val additions: Int
        get() = changes.sumOf { it.additions }

    val deletions: Int
        get() = changes.sumOf { it.deletions }

    /** "Worked for 32s", when the host timed the turn. */
    val worked: String?
        get() = durationMs?.takeIf { it > 0 }?.let { "Worked for " + ToolPresentation.duration(it) }
}

/** One row of the transcript: a group of messages, or the end of a settled turn. */
sealed interface TranscriptEntry {
    val id: String

    data class Group(val group: TranscriptGroup) : TranscriptEntry {
        override val id: String
            get() = group.id
    }

    data class Footer(val footer: TurnFooter) : TranscriptEntry {
        override val id: String
            get() = footer.id
    }
}

/**
 * How a transcript reads: turns that start with what you sent, the answer as prose, the work folded
 * behind activity lines and a footer that closes each settled turn.
 */
object TranscriptTimeline {
    /** Something you sent, which starts a turn. */
    fun startsTurn(message: Message): Boolean =
        when (message.kind) {
            "user",
            "user_rich" -> true
            "text",
            "image" -> message.role == "user"
            else -> false
        }

    /**
     * [messages] with each of [extra], oldest first, before the first turn that began after it was
     * sent; and those no turn follows.
     */
    fun placing(extra: List<Message>, messages: List<Message>): Pair<List<Message>, List<Message>> {
        if (extra.isEmpty()) return messages to extra
        val placed = ArrayList<Message>(messages.size + extra.size)
        val left = ArrayDeque(extra)
        for (message in messages) {
            val began = if (startsTurn(message)) date(message) else null
            while (began != null && left.isNotEmpty() && (date(left.first()) ?: Long.MAX_VALUE) < began) placed += left.removeFirst()
            placed += message
        }
        return placed to left.toList()
    }

    /** The agent's answer, as opposed to its work or an event. */
    fun isProse(message: Message): Boolean =
        message.role != "user" && (message.kind == "text" || message.kind == "assistant")

    /** Roughly the space a message takes, in characters. Tools and reasoning fold into a line. */
    private fun weight(message: Message): Int =
        when (message.kind) {
            "text",
            "user",
            "user_rich",
            "assistant" -> 100 + message.text.toByteArray(Charsets.UTF_8).size
            "image" -> 400
            else -> 20
        }

    /**
     * Where to start showing so that about [size] characters come before [before]. The start moves
     * back to the beginning of its turn: a turn cut in half would render half a reply (and tools
     * without their results), and its rows would change identity once the rest of it is shown.
     * Only a very long turn is cut.
     */
    fun pageStart(messages: List<Message>, before: Int, size: Int): Int {
        val end = minOf(before, messages.size)
        var start = end
        var shown = 0
        while (start > 0) {
            val atTurn =
                start < messages.size &&
                    startsTurn(messages[start]) &&
                    !startsTurn(messages[start - 1])
            if (start < end && (shown >= size * 3 || (shown >= size && atTurn))) break
            start -= 1
            shown += weight(messages[start])
        }
        return start
    }

    /**
     * The note an agent adds after every image the model reads. Older subagent transcripts saved it
     * as a user message; it is the agent talking to the model, so it draws nothing.
     */
    fun isImageNote(text: String): Boolean {
        val line = text.trim()
        if ('\n' in line || !line.endsWith("]")) return false
        if (line.startsWith("[Image source: ")) return true
        if (!line.startsWith("[Image: ")) return false
        val body = line.removePrefix("[Image: ")
        return body.startsWith("source: ") ||
            (body.startsWith("original ") &&
                ", displayed at " in body &&
                body.endsWith(" to map to original image.]"))
    }

    /** What a message you sent shows: its words without the upload trailer, and its files. */
    fun userText(message: Message): TimelineUserText {
        val references =
            message.content.array("attachments").mapNotNull { reference ->
                reference.text("id")?.let {
                    TimelineAttachment(
                        it,
                        reference.text("originalName") ?: "Attachment",
                        reference.text("mimeType") ?: "application/octet-stream",
                    )
                }
            }
        val raw = message.content.text("text") ?: message.text.takeIf { message.kind != "image" }.orEmpty()
        val (text, files) =
            when (message.kind) {
                "user_rich" -> raw to emptyList()
                "image" -> raw to listOfNotNull(TimelineAttachment.of(message))
                else -> TimelineAttachment.split(raw)
            }
        return userText(text, (references + files).distinctBy { it.id }, MessageOrigin.of(message.content.field("_source")))
    }

    /** The same for words that have no message yet, like one still being sent. */
    fun userText(
        text: String,
        attachments: List<TimelineAttachment> = emptyList(),
        origin: MessageOrigin? = null,
    ): TimelineUserText {
        val (words, badges) = MessageBadge.split(origin?.text ?: text)
        val task = SentMessage.withoutDelegation(words)
        val sent = SentMessage.of(task)
        return TimelineUserText(
            sent?.text ?: task,
            attachments,
            sent?.label,
            sent?.report,
            sent?.chatId,
            origin,
            badges,
        )
    }

    /** A message that draws nothing: an image note, empty words with no files, what asked an Intern to speak first, or what the lead was told. */
    fun isHiddenUserMessage(message: Message): Boolean {
        if (!startsTurn(message) || message.kind == "image") return false
        if (SentMessage.isIntroduction(message.content.text("_entryId") ?: message.id)) return true
        if (Lead.isNotice(message.content.field("_source"))) return true
        val user = userText(message)
        return user.attachments.isEmpty() && user.badges.isEmpty() && user.report == null && (user.text.isBlank() || isImageNote(user.text))
    }

    /**
     * The transcript's groups with a footer after each settled turn. [running] says the host
     * reports a turn in progress; the last turn then has no footer yet.
     */
    fun project(messages: List<Message>, running: Boolean = false): List<TranscriptEntry> {
        val groups = TranscriptGroup.project(messages.filterNot(::isHiddenUserMessage))
        val entries = ArrayList<TranscriptEntry>(groups.size + groups.size / 4)
        var turn = mutableListOf<TranscriptGroup>()
        var key: String? = null
        fun flush(last: Boolean) {
            val id = key
            if (id != null && turn.isNotEmpty()) {
                val rows = turn.flatMap { it.rows }
                val live =
                    last &&
                        (running ||
                            rows.any { it.message.content.text("_entryStatus") == "streaming" })
                if (!live) footer(id, turn)?.let { entries += TranscriptEntry.Footer(it) }
            }
            turn = mutableListOf()
        }
        for (group in groups) {
            val first = group.rows.first().message
            if (!group.isActivity && startsTurn(first)) {
                flush(last = false)
                entries += TranscriptEntry.Group(group)
                key = first.id
                continue
            }
            if (key == null) key = first.id
            turn += group
            entries += TranscriptEntry.Group(group)
        }
        flush(last = true)
        return entries
    }

    private fun footer(key: String, groups: List<TranscriptGroup>): TurnFooter? {
        val rows = groups.flatMap { it.rows }
        val lastWork = groups.indexOfLast { it.isActivity }
        val replies =
            groups
                .drop(lastWork + 1)
                .map { it.rows.first().message }
                .filter { isProse(it) && it.text.isNotBlank() }
        val messages = rows.flatMap { listOfNotNull(it.message, it.result) }
        val duration = durationMs(messages)
        val changes = changes(rows)
        if (replies.isEmpty() && duration == null && changes.isEmpty()) return null
        val last = messages.mapNotNull(::date).maxOrNull()
        return TurnFooter(
            "$key:footer",
            replies.joinToString("\n\n") { it.text },
            duration,
            last?.let { it + (duration ?: 0) },
            changes,
        )
    }

    /** Sum of the turn's timed entries; the desktop shows the same total. */
    private fun durationMs(messages: List<Message>): Long? {
        val seen = HashSet<String>()
        var total = 0L
        for (message in messages) {
            val entry = message.content.text("_entryId") ?: continue
            if (!seen.add(entry)) continue
            val ms = message.content.long("_durationMs") ?: continue
            if (ms > 0) total += ms
        }
        return total.takeIf { it > 0 }
    }

    /**
     * When the last turn began, for "Working for 12s": its earliest timed step, or the message that
     * started it.
     */
    fun turnStart(groups: List<TranscriptGroup>): Long? {
        val first = groups.indexOfLast { startsTurn(it.rows[0].message) }
        val work = groups.drop(first + 1).flatMap { it.rows }.mapNotNull { date(it.message) }.minOrNull()
        return work ?: groups.getOrNull(first)?.rows?.firstOrNull()?.let { date(it.message) }
    }

    private fun date(message: Message): Long? =
        message.content.long("_createdAt")
            ?: message.createdAt.takeIf { it.isNotEmpty() }?.let {
                runCatching { Instant.parse(it).toEpochMilli() }.getOrNull()
            }

    /**
     * Sums each settled edit's line counts per file. Hosts that send no stats still count an inline
     * before-and-after.
     */
    fun changes(rows: List<TranscriptRow>): List<TurnChange> {
        val totals = LinkedHashMap<String, Pair<Int, Int>>()
        fun add(path: String, added: Int, removed: Int) {
            if (path.isEmpty()) return
            val current = totals[path] ?: (0 to 0)
            totals[path] = (current.first + added) to (current.second + removed)
        }
        for (row in rows) {
            if (row.message.kind != "tool_use" || row.failed || row.running) continue
            val stats = row.message.content.array("diffStats")
            if (stats.isNotEmpty()) {
                for (stat in stats)
                    add(
                        stat.text("path").orEmpty(),
                        stat.long("additions")?.toInt() ?: 0,
                        stat.long("deletions")?.toInt() ?: 0,
                    )
                continue
            }
            val step = ToolPresentation.step(row.message)
            val category = ToolPresentation.category(step)
            if (category != ToolPresentation.Category.Edit && category != ToolPresentation.Category.Write)
                continue
            val diff = inlineDiff(row.message, step, category) ?: continue
            val (added, removed) = TextDiff.counts(diff.second.orEmpty(), diff.third)
            add(diff.first, added, removed)
        }
        return totals.map { (path, counts) -> TurnChange(path, counts.first, counts.second) }
    }

    /** An edit's path, before and after, when the host sent them inline. */
    private fun inlineDiff(
        message: Message,
        step: ToolStep,
        category: ToolPresentation.Category,
    ): Triple<String, String?, String>? {
        val content = message.content
        val inline = content.field("diff")
        inline.text("newText")?.let { new ->
            return Triple(inline.text("path") ?: step.detail, inline.text("oldText"), new)
        }
        val input = content.field("input")
        (input.text("new_string") ?: input.text("newString"))?.let { new ->
            return Triple(
                input.text("file_path") ?: input.text("path") ?: step.detail,
                input.text("old_string") ?: input.text("oldString"),
                new,
            )
        }
        val written = input.text("content")
        if (written != null && category == ToolPresentation.Category.Write)
            return Triple(step.detail, null, written)
        return null
    }
}

/** Line counts between two texts. */
object TextDiff {
    /** Lines added and removed going from [old] to [new]. */
    fun counts(old: String, new: String): Pair<Int, Int> {
        // A final newline ends the last line rather than starting an empty one.
        fun split(text: String): List<String> {
            if (text.isEmpty()) return emptyList()
            val lines = text.split('\n')
            return if (lines.last().isEmpty()) lines.dropLast(1) else lines
        }
        val before = split(old)
        val after = split(new)
        // Edits from agents are small; very large texts count as all removed, all added.
        if (before.size.toLong() * after.size > 4_000_000) return after.size to before.size
        var previous = IntArray(after.size + 1)
        var current = IntArray(after.size + 1)
        for (i in before.indices) {
            for (j in after.indices)
                current[j + 1] =
                    if (before[i] == after[j]) previous[j] + 1 else maxOf(previous[j + 1], current[j])
            val swap = previous
            previous = current
            current = swap
        }
        val common = previous[after.size]
        return (after.size - common) to (before.size - common)
    }
}
