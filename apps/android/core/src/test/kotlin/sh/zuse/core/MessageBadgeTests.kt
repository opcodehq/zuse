package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class MessageBadgeTests {
    @Test
    fun `a message carries the same badges on both phones`() {
        val file = java.io.File("../../../crates/protocol/fixtures/messages/message-badges.json")
        val cases = Json.parseToJsonElement(file.readText()).jsonObject.filterKeys { it != "_about" }
        assertTrue(cases.size >= 5)
        for ((name, case) in cases) {
            val (text, badges) = MessageBadge.split(case.text("text")!!)
            assertEquals(case.text("shown"), text, name)
            assertEquals(case.array("badges").map { it.text("label") }, badges.map { it.label }, name)
            assertEquals(case.array("badges").map { it.text("body") }, badges.map { it.body }, name)
        }
    }

    /** A user message as the host sends it, read down to its row. */
    private fun message(text: String, source: JsonElement? = null): Message {
        val parts =
            listOfNotNull(
                obj("id" to "t".json(), "kind" to "text".json(), "text" to text.json()),
                source?.let { obj("id" to "s".json(), "kind" to "messageSource".json(), "source" to it) },
            )
        val fold = CanonicalTranscript()
        fold.apply(obj("reset" to JsonArray(listOf(obj("id" to "m".json(), "role" to "user".json(), "parts" to JsonArray(parts))))))
        return fold.messages("c").single()
    }

    private fun row(text: String, source: JsonElement? = null) = TranscriptTimeline.userText(message(text, source))

    @Test
    fun `a chat's message names the chat and opens it`() {
        val header =
            "[Message from Zuse chat Edit from here (b3c91f89). Reply to it with the Zuse `send_message` tool, chat b3c91f89-2267-4861.]\n\n"
        val user = row(header + "Thanks")
        assertEquals("Edit from here", user.sender)
        assertEquals("b3c91f89-2267-4861", user.senderChatId)
        assertEquals("Thanks", user.text)
        assertEquals("Edit from here: Thanks", SentMessage.line(header + "Thanks"))
    }

    @Test
    fun `activity shows where it is from instead of the prompt`() {
        val user =
            row(
                "Activity on pull request a/b#7: a long brief",
                obj(
                    "_tag" to "github".json(),
                    "text" to "It has merge conflicts.".json(),
                    "repository" to "a/b".json(),
                    "number" to 7.json(),
                    "author" to "mia".json(),
                    "url" to "https://github.com/a/b/pull/7".json(),
                ),
            )
        assertEquals("It has merge conflicts.", user.text)
        assertEquals("mia on a/b#7", user.origin?.label)
        assertEquals("https://github.com/a/b/pull/7", user.origin?.url)
        assertEquals("#eng", MessageOrigin.of(obj("_tag" to "slack".json(), "text" to "Hi".json(), "channel" to "eng".json()))?.label)
        // A member's own message has no other text to show.
        assertNull(MessageOrigin.of(obj("_tag" to "member".json(), "name" to "Mia".json())))
    }

    @Test
    fun `a brief without words still shows`() {
        val brief = "<context label=\"PR #7 · Merge conflicts\">\nBase: `main`\n</context>"
        val message = message(brief)
        assertFalse(TranscriptTimeline.isHiddenUserMessage(message))
        val user = TranscriptTimeline.userText(message)
        assertEquals("", user.text)
        assertEquals(listOf("PR #7 · Merge conflicts"), user.badges.map { it.label })
        assertEquals("PR #7 · Merge conflicts", SentMessage.line(brief))
        assertEquals("Audit it", SentMessage.line("[Delegated by cloud workspace w, session s.]\n\nAudit it"))
    }
}
