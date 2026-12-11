package sh.zuse.core

import kotlin.test.*

class DictatedTextTests {
    @Test
    fun `guesses replace each other until a sentence settles`() {
        val said = DictatedText()
        said.hear("Fix the", settled = false)
        said.hear("Fix the sidebar.", settled = true)
        said.hear(" Then", settled = false)
        said.hear(" Then push it", settled = false)
        assertEquals("Fix the sidebar. Then push it", said.text)
        assertEquals("Fix the sidebar. Then push it", said.appended(""))
        assertEquals("Please: Fix the sidebar. Then push it", said.appended("Please:"))
        assertEquals("Please:\nFix the sidebar. Then push it", said.appended("Please:\n"))
    }

    @Test
    fun `a new sentence keeps one that never settled`() {
        val said = DictatedText()
        said.hear("Open the workspace model", settled = false)
        said.hear("Then", settled = false)
        assertEquals("Open the workspace model Then", said.text)
    }

    @Test
    fun `the last word of a recognizer is not written twice`() {
        val said = DictatedText()
        said.hear("Run the tests.", settled = true)
        said.hear("Run the tests.", settled = true, closing = true)
        assertEquals("Run the tests.", said.text)
        said.hear("Run the tests. And push.", settled = true, closing = true)
        assertEquals("Run the tests. And push.", said.text)
        // Said twice on purpose, it stays.
        val twice = DictatedText()
        twice.hear("Yes.", settled = true)
        twice.hear("Yes.", settled = true)
        assertEquals("Yes. Yes.", twice.text)
    }
}
