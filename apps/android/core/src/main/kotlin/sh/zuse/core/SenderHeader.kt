package sh.zuse.core

import kotlinx.serialization.json.*

/**
 * A message an Intern, its thread or another chat sent opens with a header that names the sender. It
 * is for the agent; a person sees the sender's name and the words. The rules are
 * crates/protocol/src/presentation/intern_message.rs, and the cases both are held to
 * crates/protocol/fixtures/messages/sender-headers.json.
 */
data class SentMessage(
    val name: String,
    val text: String,
    /** An activity notice's one line, which is all that shows of it: "Audit titles finished". */
    val report: String? = null,
    /** The chat it came from, which a tap on the sender opens. */
    val chatId: String? = null,
) {
    /** For a row of one line. */
    val line: String
        get() = report ?: "$label: $text"

    /** The name without the start of the chat's id, which another chat's name ends with. */
    val label: String
        get() {
            val id = name.substringAfterLast(" (", "").removeSuffix(")")
            val named = name.endsWith(")") && id.length >= 4 && chatId?.startsWith(id) == true
            return if (named) name.substringBeforeLast(" (") else name
        }

    companion object {
        private val prefixes = listOf("[Message from Zapper ", "[Message from Intern ", "[Message from Zot ")
        private val contexts = listOf("Zapper", "Intern", "Zot").map { "\n\n[$it execution context]\n" }
        private const val CHAT = "[Message from Zuse chat "
        private const val REPLY = ". Reply to it with the Zuse `send_message` tool, chat "
        private const val CLOUD = "[Message from cloud workspace "
        private const val DELEGATED = "[Delegated by cloud workspace "

        /** Null when [text] opens with no header: it shows as it is. */
        fun of(text: String): SentMessage? {
            if (!text.startsWith("[Message from ")) return null
            val end = text.indexOf("]\n\n")
            if (end < 0) return null
            val body = text.substring(end + 3)
            if (text.startsWith(CHAT)) {
                val header = text.substring(CHAT.length, maxOf(end, CHAT.length))
                val at = header.lastIndexOf(REPLY)
                if (at < 0 || !header.endsWith(".")) return null
                val chat = header.substring(at + REPLY.length).removeSuffix(".")
                val name = header.substring(0, at).removeSuffix(" ($chat)")
                return SentMessage(name, body, chatId = chat).takeIf { chat.isNotEmpty() && name.isNotBlank() }
            }
            if (text.startsWith(CLOUD)) {
                // It names the sending computer and chat by id only, so it reads as an Intern's.
                val ids = text.substring(CLOUD.length, maxOf(end, CLOUD.length))
                val workspace = ids.substringBefore(", session ", "")
                val session = ids.substringAfter(", session ", "")
                val whole = session.endsWith(".") && session.length > 1 && workspace.isNotEmpty()
                if (!whole) return null
                // An Intern's own header may follow, and says who it is.
                return (if (prefixes.any(body::startsWith)) of(body) else null) ?: SentMessage("Intern", body, chatId = session.removeSuffix("."))
            }
            val prefix = prefixes.firstOrNull(text::startsWith) ?: return null
            val sender =
                try {
                    WireJson.parseToJsonElement(text.substring(prefix.length, end)) as? JsonObject
                } catch (_: Exception) {
                    null
                } ?: return null
            val name = sender.text("name").orEmpty()
            val id = listOf("zapperId", "internId", "zotId").firstNotNullOfOrNull(sender::text)
            val chat = sender.text("chatId")
            if (name.isBlank() || id.isNullOrEmpty() || chat.isNullOrEmpty()) return null
            val shown = body.substring(0, contexts.map(body::indexOf).filter { it >= 0 }.minOrNull() ?: body.length)
            return SentMessage(name, shown, if (sender.flag("activity")) report(name, shown) else null, chat)
        }

        /** [text] on one line, without its header or what it carries. */
        fun line(text: String): String {
            val (words, badges) = MessageBadge.split(text)
            val task = withoutDelegation(words)
            return (of(task)?.line ?: task).trim().replace('\n', ' ').ifEmpty { badges.joinToString { it.label } }
        }

        /** A task without the line that tells its agent which computer handed it over. */
        internal fun withoutDelegation(text: String): String {
            val start = text.trimStart()
            return if (start.startsWith(DELEGATED)) start.substringAfter(']', "").trimStart() else text
        }

        /** Whether a message only asked a new Intern to speak first. Nobody wrote it, so it draws nothing. */
        fun isIntroduction(messageId: String): Boolean =
            messageId.startsWith("zapper-introduction-") || messageId.startsWith("intern-introduction-")

        private fun report(sender: String, body: String): String {
            var name = sender.removeSuffix(" · Activity")
            // What a thread was asked opens with who asked; a name cut inside that is all header.
            if (name.trimStart().startsWith(DELEGATED)) name = name.substringAfter(']', "")
            name = name.split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
            if (name.codePointCount(0, name.length) > 60) name = name.substring(0, name.offsetByCodePoints(0, 60))
            return "${name.ifEmpty { "A thread" }} ${outcome(body)}"
        }

        private fun outcome(body: String): String {
            val lines = body.lines()
            lines
                .firstOrNull { it.startsWith("Status: ") }
                ?.let { line ->
                    return when (line.removePrefix("Status: ").split(' ', '(').first()) {
                        "completed" -> "finished"
                        "waiting-input" -> "needs you"
                        "failed",
                        "outcome-unknown" -> "failed"
                        "cancelled" -> "stopped"
                        else -> "sent an update"
                    }
                }
            val entries = lines.filter { it.startsWith("## ") }
            if (entries.size > 1) return "${entries.size} updates"
            return when (entries.firstOrNull()?.substringAfterLast(" (", "")?.split(',', ')')?.first()) {
                "settled" -> "finished"
                "needsInput" -> "needs you"
                "failed" -> "failed"
                "interrupted" -> "stopped"
                else -> "sent an update"
            }
        }
    }
}
