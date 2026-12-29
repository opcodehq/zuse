package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class CanonicalTranscriptTests {
    private fun entry(id: String, text: String) =
        obj(
            "id" to id.json(),
            "parts" to
                JsonArray(
                    listOf(obj("id" to "p".json(), "kind" to "text".json(), "text" to text.json()))
                ),
        )

    @Test
    fun `reset ordered upserts removes and UTF8 appends match host contract`() {
        val fold = CanonicalTranscript()
        fold.apply(obj("reset" to JsonArray(listOf(entry("a", "hello"), entry("b", "old")))))
        val rows =
            fold.apply(
                obj(
                    "remove" to JsonArray(listOf("b".json())),
                    "upsert" to
                        JsonArray(listOf(obj("after" to "a".json(), "entry" to entry("c", "new")))),
                    "append" to
                        JsonArray(
                            listOf(
                                obj(
                                    "entry" to "a".json(),
                                    "part" to "p".json(),
                                    "text" to "🌍".json(),
                                    "len" to 9.json(),
                                )
                            )
                        ),
                    "count" to 2.json(),
                )
            )
        assertEquals(listOf("a", "c"), rows.map { it.text("id") })
        assertEquals("hello🌍", rows.first().array("parts").first().text("text"))
    }

    /** As the computer writes a message another chat sent; iPhone leaves the source out too. */
    @Test
    fun `where a message came from is not shown as text`() {
        val fold = CanonicalTranscript()
        val source = obj("id" to "s".json(), "kind" to "messageSource".json(), "source" to obj())
        val text = obj("id" to "p".json(), "kind" to "text".json(), "text" to "Look at this".json())
        fold.apply(obj("reset" to JsonArray(listOf(obj("id" to "a".json(), "role" to "user".json(), "parts" to JsonArray(listOf(source, text)))))))
        assertEquals(listOf("text"), fold.messages("chat").map { it.content.text("_tag") })
    }

    @Test
    fun `an MCP server's view leaves its tool call and no empty row`() {
        val fold = CanonicalTranscript()
        val tool = obj("id" to "t".json(), "kind" to "tool".json(), "call" to obj("kind" to "mcp".json()))
        val view = obj("id" to "v".json(), "kind" to "mcpApp".json(), "toolId" to "t".json())
        fold.apply(obj("reset" to JsonArray(listOf(obj("id" to "a".json(), "role" to "assistant".json(), "parts" to JsonArray(listOf(tool, view)))))))
        assertEquals(1, fold.messages("chat").size)
    }

    @Test
    fun `invalid delta does not corrupt last accepted state`() {
        val fold = CanonicalTranscript()
        assertFailsWith<IllegalArgumentException> { fold.apply(obj("count" to 0.json())) }
        fold.apply(obj("reset" to JsonArray(listOf(entry("a", "hello")))))
        assertFailsWith<IllegalArgumentException> {
            fold.apply(obj("remove" to JsonArray(listOf("a".json())), "count" to 1.json()))
        }
        assertEquals("a", fold.apply(obj("count" to 1.json())).single().text("id"))
    }

    @Test
    fun summarizedStepsLoadInFullWhenOpened() {
        val short =
            obj(
                "id" to "t1".json(),
                "kind" to "tool".json(),
                "resolved" to true.json(),
                "call" to obj("kind" to "exec".json(), "command" to "ls".json()),
                "outputRef" to "chat/out".json(),
            )
        val fold = CanonicalTranscript()
        fold.apply(
            obj(
                "reset" to JsonArray(listOf(obj("id" to "e1".json(), "parts" to JsonArray(listOf(short))))),
                "stepsSummarized" to true.json(),
            )
        )
        val step = fold.messages("chat").single()
        assertTrue(step.content.flag("_summarized"))
        assertEquals("e1:t1", step.id)
        val full =
            JsonObject(
                short +
                    mapOf(
                        "output" to "a\nb".json(),
                        "call" to obj("kind" to "exec".json(), "command" to "ls".json(), "input" to obj()),
                    )
            )
        val detailed = MessagePart.detailed(step, full)
        assertFalse(detailed.content.flag("_summarized"))
        assertEquals("a\nb", detailed.content.text("output"))
        assertEquals("e1", detailed.content.text("_entryId"))
        // A host that doesn't summarize sends steps as they are.
        val plain = CanonicalTranscript()
        plain.apply(obj("reset" to JsonArray(listOf(obj("id" to "e1".json(), "parts" to JsonArray(listOf(short)))))))
        assertFalse(plain.messages("chat").single().content.flag("_summarized"))
    }

}
