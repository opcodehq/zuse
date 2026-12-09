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

}
