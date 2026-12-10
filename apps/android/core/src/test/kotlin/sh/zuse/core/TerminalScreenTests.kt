package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class TerminalScreenTests {
    private fun screen(output: String, cols: Int = 20, rows: Int = 5): TerminalScreen {
        val screen = TerminalScreen(cols, rows)
        screen.feed(output)
        return screen
    }

    private val esc = "\u001B"

    @Test
    fun `huge CSI counts do not overflow or over-allocate`() {
        // Oversized move, insert and erase counts must not trap or allocate past the row.
        val shown = screen("abc$esc[99999999999C$esc[2;1H$esc[99999999999@x$esc[99999999999X")
        assertTrue(shown.cursorCol <= shown.lines[0].cells.size)
        assertTrue(shown.lines[shown.cursorLine].cells.size <= 20)
    }

    @Test
    fun `text wraps at the margin and scrolls into scrollback`() {
        val shown = screen("0123456789abcdefghijXY\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6", rows = 3)
        assertEquals("0123456789abcdefghij\nXY\nl2\nl3\nl4\nl5\nl6", shown.text)
        assertEquals(3, shown.rows)
        assertEquals(shown.lines.size - 1, shown.cursorLine)
        assertEquals(2, shown.cursorCol)
    }

    @Test
    fun `colours and attributes become styled runs`() {
        val shown = screen("$esc[1;31mred$esc[0m plain $esc[38;5;200mpink$esc[48;2;1;2;3mbg")
        val runs = shown.runs(0)
        assertEquals("red", runs[0].text)
        assertEquals(TerminalColor.Indexed(1), runs[0].style.foreground)
        assertTrue(runs[0].style.bold)
        assertEquals(" plain ", runs[1].text)
        assertEquals(TerminalStyle.Plain, runs[1].style)
        assertEquals(TerminalColor.Indexed(200), runs[2].style.foreground)
        assertEquals(TerminalColor.Rgb(1, 2, 3), runs[3].style.background)
    }

    @Test
    fun `cursor moves, erases and the cursor cell draws inverted`() {
        val shown = screen("hello world$esc[1;7H$esc[K")
        assertEquals("hello ", shown.lines[0].text)
        val runs = shown.runs(0, cursor = true)
        assertTrue(runs.last().style.inverse)
        val cleared = screen("one\r\ntwo$esc[2J")
        assertTrue(cleared.lines.takeLast(5).all { it.cells.isEmpty() })
        // A clear keeps what was on screen in scrollback.
        assertTrue(cleared.text.startsWith("one\ntwo"))
    }

    @Test
    fun `the alternate screen comes and goes without touching the main one`() {
        val shown = screen("prompt$esc[?1049hfull screen$esc[?1049l")
        assertFalse(shown.usesAlternateScreen)
        assertEquals("prompt", shown.text)
        assertEquals(6, shown.cursorCol)
        val inside = screen("prompt$esc[?1049hvim")
        assertTrue(inside.usesAlternateScreen)
        assertEquals("vim", inside.text)
    }

    @Test
    fun `queries get replies and modes are remembered`() {
        val screen = TerminalScreen(20, 5)
        val reply = screen.feed("ab$esc[6n$esc[c$esc[?1h$esc[?2004h$esc]0;title\u0007")
        assertEquals("$esc[1;3R$esc[?1;2c", reply.toString(Charsets.UTF_8))
        assertTrue(screen.applicationCursorKeys)
        assertTrue(screen.bracketedPaste)
        assertEquals("title", screen.title)
        assertEquals("$esc" + "OA", TerminalKey.Up.bytes(applicationCursor = true).toString(Charsets.UTF_8))
    }

    @Test
    fun `wide characters take two cells and UTF-8 split across reads waits`() {
        val screen = TerminalScreen(10, 3)
        val bytes = "a漢b".toByteArray(Charsets.UTF_8)
        screen.feed(bytes.copyOfRange(0, 2))
        screen.feed(bytes.copyOfRange(2, bytes.size))
        assertEquals("a漢b", screen.lines[0].text)
        assertEquals(4, screen.cursorCol)
        // Combining marks join the character before them.
        val accent = TerminalScreen(10, 3)
        accent.feed("éx")
        assertEquals("é", accent.lines[0].cells[0].text)
        assertEquals(2, accent.cursorCol)
    }

    @Test
    fun `scroll regions keep the lines outside them`() {
        val shown = screen("top\r\n$esc[2;3r$esc[2;1Ha\r\nb\r\nc", rows = 4)
        assertEquals("top", shown.lines[shown.screenTop].text)
        assertEquals("b", shown.lines[shown.screenTop + 1].text)
        assertEquals("c", shown.lines[shown.screenTop + 2].text)
    }

    @Test
    fun `resizing keeps the cursor on screen`() {
        val screen = screen("1\r\n2\r\n3\r\n4\r\n5", rows = 5)
        screen.resize(30, 2)
        assertEquals(2, screen.rows)
        assertEquals(1, screen.cursorRow)
        assertEquals("5", screen.lines[screen.cursorLine].text)
        screen.resize(30, 6)
        assertEquals(6, screen.rows)
        assertTrue(screen.cursorRow < 6)
    }

    @Test
    fun `a copy does not change with more output`() {
        val screen = TerminalScreen(10, 3)
        screen.feed("one")
        val copy = screen.copy()
        screen.feed(" two")
        assertEquals("one", copy.text)
        assertEquals("one two", screen.text)
    }

    @Test
    fun `typed text maps modifiers and newlines`() {
        assertContentEquals(byteArrayOf(0x03), TerminalInput.bytes("c", control = true))
        assertContentEquals(byteArrayOf(0x1B, 'x'.code.toByte()), TerminalInput.bytes("x", alt = true))
        assertContentEquals(byteArrayOf('l'.code.toByte(), 's'.code.toByte(), 0x0D), TerminalInput.bytes("ls\n"))
        assertEquals("$esc[200~a\rb$esc[201~", TerminalInput.paste("a\nb", bracketed = true).toString(Charsets.UTF_8))
        assertNull(TerminalInput.control('é'))
    }

    @Test
    fun `terminal stream items and shell labels`() {
        val data = TerminalStreamEvent.parse(Json.parseToJsonElement("""{"seq":3,"type":"data","data":"aGk="}"""))
        assertIs<TerminalStreamEvent.Data>(data)
        assertEquals("hi", data.bytes.toString(Charsets.UTF_8))
        val exit = TerminalStreamEvent.parse(Json.parseToJsonElement("""{"seq":4,"type":"exit","exitCode":2}"""))
        assertEquals(TerminalStreamEvent.Exit(4, 2, null), exit)
        assertNull(TerminalStreamEvent.parse(Json.parseToJsonElement("""{"type":"data","data":""}""")))
        assertEquals("zsh", TerminalSessionInfo("t", shell = "zsh-1a2b3c4d").label)
        assertEquals("bash", TerminalSessionInfo("t", shell = "bash").label)
        assertEquals("Terminal", TerminalSessionInfo("t").label)
    }
}
