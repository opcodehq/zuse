package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class TranscriptPresentationTests {
    private fun user(id: String, text: String) =
        Message(id, "s", "user", obj("_tag" to "text".json(), "text" to text.json()))

    private fun reply(id: String, text: String, vararg extra: Pair<String, JsonElement>) =
        Message(id, "s", "assistant", obj("_tag" to "text".json(), "text" to text.json(), *extra))

    private fun tool(id: String, input: JsonObject, vararg extra: Pair<String, JsonElement>) =
        Message(
            id,
            "s",
            "assistant",
            obj("_tag" to "tool_use".json(), "input" to input, "resolved" to true.json(), *extra),
        )

    private fun thinking(id: String) =
        Message(id, "s", "assistant", obj("_tag" to "reasoning".json(), "text" to "Hmm".json()))

    @Test
    fun `reasoning stays in the activity group with the tools`() {
        val entries =
            TranscriptTimeline.project(
                listOf(
                    user("u", "Fix it"),
                    thinking("r"),
                    tool("t", obj("kind" to "exec".json(), "command" to "ls".json())),
                    reply("a", "Fixed."),
                )
            )
        val groups = entries.filterIsInstance<TranscriptEntry.Group>().map { it.group }
        assertEquals(listOf("u", "r", "a"), groups.map { it.id })
        assertTrue(groups[1].isActivity)
        assertEquals(listOf(true, false), groups[1].rows.map { it.isThinking })
    }

    @Test
    fun `a settled turn closes with its reply time and changes`() {
        val entries =
            TranscriptTimeline.project(
                listOf(
                    user("u", "Fix it"),
                    tool(
                        "t",
                        obj("kind" to "editFile".json(), "path" to "src/a.rs".json()),
                        "diffStats" to
                            JsonArray(
                                listOf(
                                    obj(
                                        "path" to "src/a.rs".json(),
                                        "additions" to JsonPrimitive(3),
                                        "deletions" to JsonPrimitive(1),
                                    )
                                )
                            ),
                        "_entryId" to "e1".json(),
                        "_durationMs" to JsonPrimitive(65_000),
                        "_createdAt" to JsonPrimitive(1_000),
                    ),
                    tool(
                        "w",
                        obj("kind" to "unknown".json()),
                        "input" to
                            obj(
                                "file_path" to "b.txt".json(),
                                "old_string" to "one\ntwo\n".json(),
                                "new_string" to "one\n2\nthree\n".json(),
                            ),
                    ),
                    reply("a", "Fixed the parser.", "_entryId" to "e1".json()),
                    user("u2", "Thanks"),
                    reply("b", "Any time."),
                ),
                running = true,
            )
        assertEquals(listOf("u", "t", "a", "u:footer", "u2", "b"), entries.map { it.id })
        val footer = (entries[3] as TranscriptEntry.Footer).footer
        assertEquals("Fixed the parser.", footer.text)
        assertEquals("Worked for 1m 5s", footer.worked)
        assertEquals(66_000L, footer.finishedAt)
        assertEquals(listOf(TurnChange("src/a.rs", 3, 1)), footer.changes.take(1))
        // The running turn has no footer yet.
        assertTrue(entries.last() is TranscriptEntry.Group)
        val settled = TranscriptTimeline.project(listOf(user("u", "Hi"), reply("a", "Hello")))
        assertEquals("u:footer", settled.last().id)
    }

    @Test
    fun `inline edits count their changed lines`() {
        assertEquals(2 to 1, TextDiff.counts("one\ntwo\n", "one\n2\nthree\n"))
        assertEquals(3 to 0, TextDiff.counts("", "a\nb\nc"))
        val rows =
            listOf(
                TranscriptRow(
                    Message(
                        "e",
                        "s",
                        "assistant",
                        obj(
                            "_tag" to "tool_use".json(),
                            "tool" to "Edit".json(),
                            "input" to
                                obj(
                                    "file_path" to "x.kt".json(),
                                    "old_string" to "a".json(),
                                    "new_string" to "b".json(),
                                ),
                        ),
                    )
                )
            )
        assertEquals(listOf(TurnChange("x.kt", 1, 1)), TranscriptTimeline.changes(rows))
    }

    @Test
    fun `pages start at a turn so it is never cut in half`() {
        val messages =
            (0 until 10).flatMap {
                listOf(user("u$it", "q".repeat(50)), reply("a$it", "r".repeat(400)))
            }
        val start = TranscriptTimeline.pageStart(messages, messages.size, 1_000)
        assertTrue(TranscriptTimeline.startsTurn(messages[start]))
        assertTrue(start in 1 until messages.size - 2)
        val earlier = TranscriptTimeline.pageStart(messages, start, 1_000)
        assertTrue(earlier < start && TranscriptTimeline.startsTurn(messages[earlier]))
        assertEquals(0, TranscriptTimeline.pageStart(messages, messages.size, 1_000_000))
    }

    @Test
    fun `upload trailers become attachments and image notes draw nothing`() {
        val (text, files) =
            TimelineAttachment.split(
                "Look at this\n\nAttached images (local files):\n- /tmp/up/0123abcd-shot.png\n- /tmp/notes.md"
            )
        assertEquals("Look at this", text)
        assertEquals(listOf("shot.png", "notes.md"), files.map { it.name })
        assertEquals(listOf(true, false), files.map { it.isImage })
        assertEquals(
            "",
            TimelineAttachment.split(
                    "See the attached image(s).\n\nattached images (local files):\n- /a.png"
                )
                .first,
        )
        assertEquals("plain" to emptyList(), TimelineAttachment.split("plain"))
        assertTrue(TranscriptTimeline.isImageNote("[Image source: /tmp/a.png]"))
        assertTrue(
            TranscriptTimeline.isImageNote(
                "[Image: original 10x10, displayed at 5x5. Multiply coordinates by 2 to map to original image.]"
            )
        )
        assertFalse(TranscriptTimeline.isImageNote("[Image] hello"))
        val entries =
            TranscriptTimeline.project(listOf(user("n", "[Image source: /a.png]"), reply("a", "ok")))
        assertEquals(listOf("a", "a:footer"), entries.map { it.id })
    }

    @Test
    fun `work sums up in order of first use and names a single file`() {
        val rows =
            listOf(
                tool("r1", obj("kind" to "readFile".json(), "path" to "a.py".json())),
                tool("r2", obj("kind" to "readFile".json(), "path" to "b.py".json())),
                tool("e", obj("kind" to "editFile".json(), "path" to "src/calc.py".json())),
                tool("c1", obj("kind" to "exec".json(), "command" to "make".json())),
                tool(
                    "c2",
                    obj("kind" to "exec".json(), "command" to "test".json()),
                    "isError" to true.json(),
                ),
            )
                .map { TranscriptRow(it) }
        assertEquals(
            "Read 2 files · edited calc.py · ran 2 commands · 1 failed",
            ToolPresentation.summary(rows),
        )
        assertEquals(
            "Read 2 files · edited calc.py · ran 2 commands",
            ToolPresentation.summary(rows, failures = false),
        )
        assertEquals("Running test", ToolPresentation.liveTitle(rows))
        assertEquals("1m 5s", ToolPresentation.duration(65_000))
        assertEquals("1s", ToolPresentation.duration(10))
    }
}

class MarkdownBlockTests {
    @Test
    fun `fences diagrams and file citations become their own blocks`() {
        val blocks =
            MarkdownBlock.parse(
                "Changed it in :codex-file-citation{path=\"src/a.rs\" purpose=\"fix\"} today.\n\n" +
                    "```kotlin\nval x = 1\n```\n\n```mermaid\ngraph TD\n```"
            )
        assertEquals(
            listOf(
                MarkdownBlock(false, "Changed it in "),
                MarkdownBlock(false, "src/a.rs", citation = true),
                MarkdownBlock(false, " today."),
                MarkdownBlock(false, "val x = 1", "kotlin"),
                MarkdownBlock(true, "graph TD", "mermaid"),
            ),
            blocks,
        )
    }

    @Test
    fun `citations in code stay literal and bad ones stay text`() {
        val inline = "Use `:codex-file-citation{path=\"a\"}` here"
        assertEquals(listOf(MarkdownBlock(false, inline)), MarkdownBlock.parse(inline))
        val broken = "See :codex-file-citation{path=a}"
        assertEquals(listOf(MarkdownBlock(false, broken)), MarkdownBlock.parse(broken))
        val indented = "    :codex-file-citation{path=\"a\"}"
        assertEquals(1, MarkdownBlock.splitCitations(indented).size)
    }

    @Test
    fun `long prose splits before paragraphs but never inside a list`() {
        val paragraph = "word ".repeat(200).trim()
        val text = "$paragraph\n\n- one\n- two\n\n$paragraph\n\n> quoted\n\nafter"
        val sections = MarkdownBlock.sections(text)
        assertEquals(listOf("$paragraph\n\n- one\n- two", paragraph, "> quoted", "after"), sections)
        assertEquals(listOf("[a]: b\n\nx"), MarkdownBlock.sections("[a]: b\n\nx"))
        val blocks = MarkdownBlock.parse(text).map { it.content }
        assertEquals(listOf("after"), MarkdownBlock.tail(MarkdownBlock.parse(text), 1).map { it.content })
        assertEquals(sections, blocks)
        assertTrue(MarkdownBlock(false, "# Title").startsWithHeading)
    }
}
