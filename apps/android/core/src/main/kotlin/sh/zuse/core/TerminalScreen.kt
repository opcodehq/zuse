package sh.zuse.core

/** A terminal colour: the theme's default, one of the 256 indexed colours, or 24-bit. */
sealed interface TerminalColor {
    data object Standard : TerminalColor

    data class Indexed(val index: Int) : TerminalColor

    data class Rgb(val red: Int, val green: Int, val blue: Int) : TerminalColor
}

/** How a cell is drawn (SGR attributes). */
data class TerminalStyle(
    val foreground: TerminalColor = TerminalColor.Standard,
    val background: TerminalColor = TerminalColor.Standard,
    val bold: Boolean = false,
    val dim: Boolean = false,
    val italic: Boolean = false,
    val underline: Boolean = false,
    val inverse: Boolean = false,
) {
    companion object {
        val Plain = TerminalStyle()
    }
}

data class TerminalCell(
    val text: String,
    val style: TerminalStyle = TerminalStyle.Plain,
    /** The right half of a double-width character; it draws nothing. */
    val continuation: Boolean = false,
) {
    companion object {
        val Space = TerminalCell(" ")

        fun blank(style: TerminalStyle) = TerminalCell(" ", TerminalStyle(background = style.background))
    }
}

/** One line of cells. Lines never change in place, so a copy of the screen is cheap. */
data class TerminalLine(val cells: List<TerminalCell> = emptyList()) {
    val text: String
        get() = cells.filter { !it.continuation }.joinToString("") { it.text }
}

/** A stretch of one line drawn in one style. */
data class TerminalRun(val text: String, val style: TerminalStyle)

/**
 * A small VT100/xterm screen: enough of the protocol for shells, prompts and line-oriented tools. It
 * keeps scrollback, SGR colours and attributes, cursor movement and erasing, scroll regions, the
 * alternate screen, and answers cursor and device queries. It doesn't draw box-drawing charsets,
 * mouse reporting or reflow lines on resize.
 */
class TerminalScreen(cols: Int = 80, rows: Int = 24, val scrollback: Int = 2000) {
    var cols: Int = maxOf(2, cols)
        private set

    var rows: Int = maxOf(1, rows)
        private set

    /** Scrollback followed by the screen: the last [rows] lines are the screen. */
    private var buffer: MutableList<TerminalLine> = MutableList(this.rows) { TerminalLine() }

    val lines: List<TerminalLine>
        get() = buffer

    /** Cursor position on the screen, zero-based. */
    var cursorRow = 0
        private set

    var cursorCol = 0
        private set

    var cursorVisible = true
        private set

    /** Arrow keys send `ESC O A` rather than `ESC [ A` (DECCKM), as full-screen programs ask. */
    var applicationCursorKeys = false
        private set

    var bracketedPaste = false
        private set

    var title: String? = null
        private set

    private data class Saved(val row: Int, val col: Int, val style: TerminalStyle)

    private data class Alternate(val lines: MutableList<TerminalLine>, val row: Int, val col: Int)

    private enum class State {
        Ground,
        Escape,
        SkipOne,
        Csi,
        Osc,
        OscEscape,
        Text,
        TextEscape,
    }

    private var style = TerminalStyle.Plain
    private var pendingWrap = false
    private var saved: Saved? = null
    private var scrollTop = 0
    private var scrollBottom = this.rows - 1
    private var alternate: Alternate? = null
    private var state = State.Ground
    private val sequence = StringBuilder()
    private val utf8 = ArrayList<Int>(4)
    private val replies = java.io.ByteArrayOutputStream()

    /** Index of the screen's first line in [lines]. */
    val screenTop: Int
        get() = buffer.size - rows

    /** The cursor's line in [lines]. */
    val cursorLine: Int
        get() = screenTop + cursorRow

    val usesAlternateScreen: Boolean
        get() = alternate != null

    /** A copy to draw from while this one takes more output. */
    fun copy(): TerminalScreen {
        val other = TerminalScreen(cols, rows, scrollback)
        other.buffer = buffer.toMutableList()
        other.cursorRow = cursorRow
        other.cursorCol = cursorCol
        other.cursorVisible = cursorVisible
        other.applicationCursorKeys = applicationCursorKeys
        other.bracketedPaste = bracketedPaste
        other.title = title
        return other
    }

    // MARK: Input

    /** Feeds program output. Returns bytes the terminal has to send back (query replies). */
    fun feed(bytes: ByteArray): ByteArray {
        for (byte in bytes) consume(byte.toInt() and 0xFF)
        flushUtf8(final = false)
        val reply = replies.toByteArray()
        replies.reset()
        return reply
    }

    fun feed(text: String): ByteArray = feed(text.toByteArray(Charsets.UTF_8))

    private fun consume(byte: Int) {
        when (state) {
            State.Ground ->
                when {
                    byte == 0x1B -> {
                        flushUtf8(final = true)
                        state = State.Escape
                    }
                    byte < 0x20 || byte == 0x7F -> {
                        flushUtf8(final = true)
                        control(byte)
                    }
                    else -> {
                        utf8.add(byte)
                        flushUtf8(final = false)
                    }
                }
            State.Escape -> escape(byte)
            State.SkipOne -> state = State.Ground
            State.Csi ->
                when {
                    byte == 0x1B -> state = State.Escape
                    byte in 0x40..0x7E -> {
                        csi(byte)
                        state = State.Ground
                    }
                    byte < 0x20 -> control(byte)
                    else -> {
                        sequence.append(byte.toChar())
                        if (sequence.length > 64) state = State.Ground
                    }
                }
            State.Osc ->
                when {
                    byte == 0x07 -> {
                        osc()
                        state = State.Ground
                    }
                    byte == 0x1B -> state = State.OscEscape
                    sequence.length < 4096 -> sequence.append(byte.toChar())
                }
            State.OscEscape -> {
                osc()
                state = State.Ground
                if (byte != 0x5C) consume(byte)
            }
            State.Text ->
                if (byte == 0x1B) state = State.TextEscape else if (byte == 0x07) state = State.Ground
            State.TextEscape -> state = if (byte == 0x5C) State.Ground else State.Text
        }
    }

    private fun escape(byte: Int) {
        state = State.Ground
        when (byte) {
            0x5B -> { // [
                sequence.setLength(0)
                state = State.Csi
            }
            0x5D -> { // ]
                sequence.setLength(0)
                state = State.Osc
            }
            0x50, 0x5F, 0x5E, 0x58 -> state = State.Text // P _ ^ X: strings this terminal ignores
            0x28, 0x29, 0x2A, 0x2B, 0x23, 0x25, 0x20 -> state = State.SkipOne // charsets, line sizes
            0x37 -> saved = Saved(cursorRow, cursorCol, style) // 7
            0x38 -> restoreCursor() // 8
            0x44 -> lineFeed() // D
            0x45 -> { // E
                carriageReturn()
                lineFeed()
            }
            0x4D -> reverseIndex() // M
            0x63 -> reset() // c
        }
    }

    private fun control(byte: Int) {
        when (byte) {
            0x08 -> {
                pendingWrap = false
                if (cursorCol > 0) cursorCol -= 1
            }
            0x09 -> {
                pendingWrap = false
                cursorCol = minOf(cols - 1, (cursorCol / 8 + 1) * 8)
            }
            0x0A, 0x0B, 0x0C -> lineFeed()
            0x0D -> carriageReturn()
        }
    }

    // MARK: Text

    private fun flushUtf8(final: Boolean) {
        while (utf8.isNotEmpty()) {
            val lead = utf8[0]
            val length =
                when (lead) {
                    in 0x00 until 0x80 -> 1
                    in 0xC2 until 0xE0 -> 2
                    in 0xE0 until 0xF0 -> 3
                    in 0xF0 until 0xF5 -> 4
                    else -> 0
                }
            if (length == 0) {
                utf8.removeAt(0)
                put(0xFFFD)
                continue
            }
            if (utf8.size < length) {
                // A sequence split across reads waits for the rest, unless a control byte cut it.
                if (!final) return
                utf8.clear()
                put(0xFFFD)
                return
            }
            val chunk = utf8.subList(0, length).toList()
            repeat(length) { utf8.removeAt(0) }
            if (chunk.drop(1).any { it and 0xC0 != 0x80 }) {
                put(0xFFFD)
                continue
            }
            val point =
                when (length) {
                    1 -> chunk[0]
                    2 -> (chunk[0] and 0x1F shl 6) or (chunk[1] and 0x3F)
                    3 -> (chunk[0] and 0x0F shl 12) or (chunk[1] and 0x3F shl 6) or (chunk[2] and 0x3F)
                    else ->
                        (chunk[0] and 0x07 shl 18) or
                            (chunk[1] and 0x3F shl 12) or
                            (chunk[2] and 0x3F shl 6) or
                            (chunk[3] and 0x3F)
                }
            // Overlong forms, surrogates and points past Unicode aren't characters.
            val valid =
                when (length) {
                    3 -> point >= 0x800 && point !in 0xD800..0xDFFF
                    4 -> point in 0x10000..0x10FFFF
                    else -> true
                }
            put(if (valid) point else 0xFFFD)
        }
    }

    private fun put(point: Int) {
        val type = Character.getType(point)
        if (
            type == Character.NON_SPACING_MARK.toInt() ||
                type == Character.ENCLOSING_MARK.toInt() ||
                point == 0x200D ||
                point in 0xFE00..0xFE0F
        ) {
            appendToPrevious(point)
            return
        }
        val width = width(point)
        if (pendingWrap || (width == 2 && cursorCol == cols - 1)) {
            pendingWrap = false
            carriageReturn()
            lineFeed()
        }
        val index = cursorLine
        val text = String(Character.toChars(point))
        write(TerminalCell(text, style), cursorCol, index)
        if (width == 2 && cursorCol + 1 < cols)
            write(TerminalCell("", style, continuation = true), cursorCol + 1, index)
        if (cursorCol + width >= cols) {
            cursorCol = cols - 1
            pendingWrap = true
        } else cursorCol += width
    }

    private fun appendToPrevious(point: Int) {
        val index = cursorLine
        val cells = buffer[index].cells
        var column = if (pendingWrap) cursorCol else cursorCol - 1
        while (column > 0 && column < cells.size && cells[column].continuation) column -= 1
        if (column < 0 || column >= cells.size) return
        val updated = cells.toMutableList()
        updated[column] = cells[column].copy(text = cells[column].text + String(Character.toChars(point)))
        buffer[index] = TerminalLine(updated)
    }

    private fun write(cell: TerminalCell, column: Int, index: Int) {
        val cells = buffer[index].cells.toMutableList()
        while (cells.size <= column) cells.add(TerminalCell.Space)
        // Overwriting half of a wide character clears the other half.
        if (cells[column].continuation && column > 0) cells[column - 1] = TerminalCell.Space
        if (column + 1 < cells.size && cells[column + 1].continuation && !cell.continuation)
            cells[column + 1] = TerminalCell.Space
        cells[column] = cell
        buffer[index] = TerminalLine(cells)
    }

    // MARK: Movement

    private fun carriageReturn() {
        pendingWrap = false
        cursorCol = 0
    }

    private fun lineFeed() {
        pendingWrap = false
        if (cursorRow == scrollBottom) scrollUp(1) else if (cursorRow < rows - 1) cursorRow += 1
    }

    private fun reverseIndex() {
        pendingWrap = false
        if (cursorRow == scrollTop) scrollDown(1) else if (cursorRow > 0) cursorRow -= 1
    }

    private fun scrollUp(requested: Int, feedsScrollback: Boolean = true) {
        val count = minOf(requested, scrollBottom - scrollTop + 1)
        if (count <= 0) return
        if (feedsScrollback && scrollTop == 0 && scrollBottom == rows - 1 && alternate == null) {
            // The whole main screen scrolls: the top lines go to scrollback.
            repeat(count) { buffer.add(blankLine()) }
            val excess = buffer.size - rows - scrollback
            if (excess > 0) buffer.subList(0, excess).clear()
        } else {
            val top = screenTop + scrollTop
            val bottom = screenTop + scrollBottom
            buffer.subList(top, top + count).clear()
            buffer.addAll(bottom - count + 1, List(count) { blankLine() })
        }
    }

    private fun scrollDown(requested: Int) {
        val count = minOf(requested, scrollBottom - scrollTop + 1)
        if (count <= 0) return
        val top = screenTop + scrollTop
        val bottom = screenTop + scrollBottom
        buffer.subList(bottom - count + 1, bottom + 1).clear()
        buffer.addAll(top, List(count) { blankLine() })
    }

    private fun blankLine(): TerminalLine =
        if (style.background == TerminalColor.Standard) TerminalLine()
        else TerminalLine(List(cols) { TerminalCell.blank(style) })

    private fun moveTo(row: Int, col: Int) {
        pendingWrap = false
        cursorRow = row.coerceIn(0, rows - 1)
        cursorCol = col.coerceIn(0, cols - 1)
    }

    private fun restoreCursor() {
        val saved = saved
        if (saved == null) {
            moveTo(0, 0)
            return
        }
        moveTo(saved.row, saved.col)
        style = saved.style
    }

    // MARK: Control sequences

    private fun csi(final: Int) {
        var body = sequence.toString()
        var prefix: Char? = null
        if (body.isNotEmpty() && body[0].code in 0x3C..0x3F) {
            prefix = body[0]
            body = body.substring(1)
        }
        // Intermediate bytes (cursor shape, soft reset and the like) select nothing drawn here.
        if (body.any { it.code in 0x20..0x2F }) return
        val params: List<Int?> =
            body.split(';').flatMap { it.split(':') }.map { part ->
                // A sequence can ask for any count; cap it so adding it to a coordinate can't
                // overflow.
                part.toLongOrNull()?.coerceIn(-1_000_000, 1_000_000)?.toInt()
            }
        fun value(index: Int, fallback: Int = 1): Int {
            val number = params.getOrNull(index) ?: return fallback
            return if (number > 0) number else fallback
        }
        val f = final.toChar()
        when (prefix) {
            null ->
                when (f) {
                    'A' -> moveTo(cursorRow - value(0), cursorCol)
                    'B', 'e' -> moveTo(cursorRow + value(0), cursorCol)
                    'C', 'a' -> moveTo(cursorRow, cursorCol + value(0))
                    'D' -> moveTo(cursorRow, cursorCol - value(0))
                    'E' -> moveTo(cursorRow + value(0), 0)
                    'F' -> moveTo(cursorRow - value(0), 0)
                    'G', '`' -> moveTo(cursorRow, value(0) - 1)
                    'H', 'f' -> moveTo(value(0) - 1, value(1) - 1)
                    'd' -> moveTo(value(0) - 1, cursorCol)
                    'J' -> eraseDisplay(value(0, 0))
                    'K' -> eraseLine(value(0, 0))
                    'L' -> insertLines(value(0))
                    'M' -> deleteLines(value(0))
                    'P' -> deleteCharacters(value(0))
                    '@' -> insertCharacters(value(0))
                    'X' -> eraseCharacters(value(0))
                    'S' -> scrollUp(value(0))
                    'T' -> scrollDown(value(0))
                    'r' -> {
                        val top = value(0) - 1
                        val bottom = minOf(value(1, rows), rows) - 1
                        if (top < bottom) {
                            scrollTop = top
                            scrollBottom = bottom
                        } else {
                            scrollTop = 0
                            scrollBottom = rows - 1
                        }
                        moveTo(0, 0)
                    }
                    's' -> saved = Saved(cursorRow, cursorCol, style)
                    'u' -> restoreCursor()
                    'm' -> graphics(params)
                    'n' -> {
                        if (value(0, 0) == 5) reply("\u001B[0n")
                        if (value(0, 0) == 6) reply("\u001B[${cursorRow + 1};${cursorCol + 1}R")
                    }
                    'c' -> reply("\u001B[?1;2c")
                }
            '>' -> if (f == 'c') reply("\u001B[>0;10;1c")
            '?' ->
                if (f == 'h' || f == 'l') params.filterNotNull().forEach { privateMode(it, f == 'h') }
        }
    }

    private fun reply(text: String) = replies.write(text.toByteArray(Charsets.UTF_8))

    private fun privateMode(mode: Int, on: Boolean) {
        when (mode) {
            1 -> applicationCursorKeys = on
            25 -> cursorVisible = on
            2004 -> bracketedPaste = on
            47, 1047, 1049 -> {
                val main = alternate
                if (on && main == null) {
                    if (mode == 1049) saved = Saved(cursorRow, cursorCol, style)
                    alternate = Alternate(buffer, cursorRow, cursorCol)
                    buffer = MutableList(rows) { TerminalLine() }
                    scrollTop = 0
                    scrollBottom = rows - 1
                    moveTo(0, 0)
                } else if (!on && main != null) {
                    alternate = null
                    buffer = main.lines
                    normalize()
                    scrollTop = 0
                    scrollBottom = rows - 1
                    moveTo(main.row, main.col)
                    if (mode == 1049) restoreCursor()
                }
            }
        }
    }

    private fun graphics(params: List<Int?>) {
        val codes = if (params.isEmpty()) listOf(0) else params.map { it ?: 0 }
        var index = 0
        fun clamp(value: Int) = value.coerceIn(0, 255)
        fun extended(): TerminalColor? {
            if (index + 1 >= codes.size) return null
            if (codes[index + 1] == 5 && index + 2 < codes.size) {
                index += 2
                return TerminalColor.Indexed(clamp(codes[index]))
            }
            if (codes[index + 1] == 2 && index + 4 < codes.size) {
                val color =
                    TerminalColor.Rgb(clamp(codes[index + 2]), clamp(codes[index + 3]), clamp(codes[index + 4]))
                index += 4
                return color
            }
            return null
        }
        while (index < codes.size) {
            val code = codes[index]
            style =
                when (code) {
                    0 -> TerminalStyle.Plain
                    1 -> style.copy(bold = true)
                    2 -> style.copy(dim = true)
                    3 -> style.copy(italic = true)
                    4 -> style.copy(underline = true)
                    7 -> style.copy(inverse = true)
                    21, 22 -> style.copy(bold = false, dim = false)
                    23 -> style.copy(italic = false)
                    24 -> style.copy(underline = false)
                    27 -> style.copy(inverse = false)
                    in 30..37 -> style.copy(foreground = TerminalColor.Indexed(code - 30))
                    38 -> extended()?.let { style.copy(foreground = it) } ?: style
                    39 -> style.copy(foreground = TerminalColor.Standard)
                    in 40..47 -> style.copy(background = TerminalColor.Indexed(code - 40))
                    48 -> extended()?.let { style.copy(background = it) } ?: style
                    49 -> style.copy(background = TerminalColor.Standard)
                    in 90..97 -> style.copy(foreground = TerminalColor.Indexed(code - 90 + 8))
                    in 100..107 -> style.copy(background = TerminalColor.Indexed(code - 100 + 8))
                    else -> style
                }
            index += 1
        }
    }

    private fun osc() {
        val text = String(sequence.map { it.code.toByte() }.toByteArray(), Charsets.UTF_8)
        val separator = text.indexOf(';')
        if (separator < 0) return
        val code = text.substring(0, separator)
        if (code == "0" || code == "2") title = text.substring(separator + 1)
    }

    // MARK: Editing

    private fun eraseLine(mode: Int) {
        pendingWrap = false
        val index = cursorLine
        var cells = buffer[index].cells.toMutableList()
        val blank = TerminalCell.blank(style)
        when (mode) {
            0 -> {
                if (cells.size > cursorCol) cells = cells.subList(0, cursorCol).toMutableList()
                if (style.background != TerminalColor.Standard)
                    while (cells.size < cols) cells.add(blank)
            }
            1 -> {
                while (cells.size <= cursorCol) cells.add(TerminalCell.Space)
                for (column in 0..cursorCol) cells[column] = blank
            }
            else ->
                cells =
                    if (style.background == TerminalColor.Standard) mutableListOf()
                    else MutableList(cols) { blank }
        }
        buffer[index] = TerminalLine(cells)
    }

    private fun eraseDisplay(mode: Int) {
        val top = screenTop
        when (mode) {
            0 -> {
                eraseLine(0)
                for (index in cursorLine + 1 until buffer.size) buffer[index] = blankLine()
            }
            1 -> {
                eraseLine(1)
                for (index in top until cursorLine) buffer[index] = blankLine()
            }
            3 -> {
                // Clear scrollback too.
                if (alternate == null) buffer.subList(0, top).clear()
                for (index in buffer.indices) buffer[index] = blankLine()
            }
            else -> {
                val screen = buffer.subList(top, buffer.size)
                if (alternate == null && screen.any { it.cells.isNotEmpty() }) {
                    // Like xterm, a clear keeps what was on screen in scrollback.
                    val used = screen.indexOfLast { it.cells.isNotEmpty() } + 1
                    repeat(used) { buffer.add(TerminalLine()) }
                    val excess = buffer.size - rows - scrollback
                    if (excess > 0) buffer.subList(0, excess).clear()
                }
                for (index in screenTop until buffer.size) buffer[index] = blankLine()
            }
        }
    }

    private fun insertLines(count: Int) {
        if (cursorRow < scrollTop || cursorRow > scrollBottom) return
        val top = scrollTop
        scrollTop = cursorRow
        scrollDown(count)
        scrollTop = top
        cursorCol = 0
    }

    private fun deleteLines(count: Int) {
        if (cursorRow < scrollTop || cursorRow > scrollBottom) return
        val top = scrollTop
        scrollTop = cursorRow
        // Deleting lines never feeds scrollback.
        scrollUp(count, feedsScrollback = false)
        scrollTop = top
        cursorCol = 0
    }

    private fun deleteCharacters(count: Int) {
        pendingWrap = false
        val index = cursorLine
        val cells = buffer[index].cells
        if (cells.size <= cursorCol) return
        val end = minOf(cells.size, cursorCol + count)
        buffer[index] = TerminalLine(cells.subList(0, cursorCol) + cells.subList(end, cells.size))
    }

    private fun insertCharacters(count: Int) {
        pendingWrap = false
        val index = cursorLine
        val cells = buffer[index].cells
        if (cells.size <= cursorCol) return
        // Only the cells up to the right margin can survive, so never allocate more than those.
        val inserted = minOf(count, cols - cursorCol)
        val next =
            (cells.subList(0, cursorCol) + List(inserted) { TerminalCell.blank(style) } +
                cells.subList(cursorCol, cells.size))
        buffer[index] = TerminalLine(if (next.size > cols) next.subList(0, cols) else next)
    }

    private fun eraseCharacters(count: Int) {
        pendingWrap = false
        val index = cursorLine
        val cells = buffer[index].cells.toMutableList()
        val end = minOf(cols, cursorCol + count)
        for (column in cursorCol until end) if (column < cells.size) cells[column] = TerminalCell.blank(style)
        buffer[index] = TerminalLine(cells)
    }

    private fun reset() {
        buffer = MutableList(rows) { TerminalLine() }
        cursorRow = 0
        cursorCol = 0
        cursorVisible = true
        applicationCursorKeys = false
        bracketedPaste = false
        title = null
        style = TerminalStyle.Plain
        pendingWrap = false
        saved = null
        scrollTop = 0
        scrollBottom = rows - 1
        alternate = null
        state = State.Ground
        sequence.setLength(0)
        utf8.clear()
    }

    // MARK: Size

    /** Takes a new size. Lines keep their length: they are cut when drawn, not rewrapped. */
    fun resize(cols: Int, rows: Int) {
        val newCols = maxOf(2, cols)
        val newRows = maxOf(1, rows)
        if (newCols == this.cols && newRows == this.rows) return
        if (newRows > this.rows) {
            repeat(newRows - this.rows) { buffer.add(TerminalLine()) }
        } else if (newRows < this.rows) {
            var excess = this.rows - newRows
            // Blank lines under the cursor go first, then the top of the screen scrolls away.
            while (excess > 0 && buffer.size - 1 > cursorLine && buffer.last().cells.isEmpty()) {
                buffer.removeAt(buffer.size - 1)
                excess -= 1
            }
            cursorRow -= excess
        }
        this.rows = newRows
        this.cols = newCols
        normalize()
        scrollTop = 0
        scrollBottom = newRows - 1
        pendingWrap = false
        cursorRow = cursorRow.coerceIn(0, newRows - 1)
        cursorCol = minOf(cursorCol, newCols - 1)
        alternate?.let { main ->
            // The saved main screen is resized when it comes back.
            alternate = Alternate(main.lines, minOf(main.row, newRows - 1), minOf(main.col, newCols - 1))
        }
    }

    private fun normalize() {
        while (buffer.size < rows) buffer.add(TerminalLine())
    }

    // MARK: Drawing

    /** One line as styled runs. With [cursor], the cell under the cursor is drawn inverted. */
    fun runs(line: Int, cursor: Boolean = false): List<TerminalRun> {
        if (line !in buffer.indices) return emptyList()
        val cells = buffer[line].cells.toMutableList()
        if (cursor && cursorVisible && line == cursorLine) {
            while (cells.size <= cursorCol) cells.add(TerminalCell.Space)
            var cell = cells[cursorCol]
            if (cell.continuation && cursorCol > 0) cell = cells[cursorCol - 1]
            cells[cursorCol] = cell.copy(style = cell.style.copy(inverse = !cell.style.inverse))
            if (cursorCol + 1 < cells.size && cells[cursorCol + 1].continuation) {
                val next = cells[cursorCol + 1]
                cells[cursorCol + 1] = next.copy(style = next.style.copy(inverse = !next.style.inverse))
            }
        }
        val runs = mutableListOf<TerminalRun>()
        val text = StringBuilder()
        var current: TerminalStyle? = null
        for (cell in cells) {
            if (cell.continuation) continue
            if (current != null && current != cell.style) {
                runs += TerminalRun(text.toString(), current)
                text.setLength(0)
            }
            current = cell.style
            text.append(cell.text)
        }
        if (current != null) runs += TerminalRun(text.toString(), current)
        return runs
    }

    /** The whole buffer as plain text, for copying and tests. */
    val text: String
        get() = buffer.map { it.text }.dropLastWhile { it.isEmpty() }.joinToString("\n")

    companion object {
        /** Columns a character takes: two for East Asian wide characters and emoji. */
        fun width(point: Int): Int =
            when (point) {
                in 0x1100..0x115F,
                in 0x2E80..0x303E,
                in 0x3041..0x33FF,
                in 0x3400..0x4DBF,
                in 0x4E00..0x9FFF,
                in 0xA000..0xA4CF,
                in 0xAC00..0xD7A3,
                in 0xF900..0xFAFF,
                in 0xFE30..0xFE4F,
                in 0xFF00..0xFF60,
                in 0xFFE0..0xFFE6,
                in 0x20000..0x3FFFD -> 2
                else -> if (emojiPresentation(point)) 2 else 1
            }

        /** Characters drawn as emoji by default, which take two columns. */
        private fun emojiPresentation(point: Int): Boolean =
            point in 0x1F300..0x1F64F ||
                point in 0x1F680..0x1F6FF ||
                point in 0x1F900..0x1FAFF ||
                point in 0x1F1E6..0x1F1FF ||
                point in 0x1F004..0x1F004 ||
                point == 0x1F0CF ||
                point == 0x1F18E ||
                point in 0x1F191..0x1F19A ||
                point in 0x1F201..0x1F251 ||
                point in setOf(
                    0x231A, 0x231B, 0x23E9, 0x23EA, 0x23EB, 0x23EC, 0x23F0, 0x23F3, 0x25FD, 0x25FE,
                    0x2614, 0x2615, 0x267F, 0x2693, 0x26A1, 0x26AA, 0x26AB, 0x26BD, 0x26BE, 0x26C4,
                    0x26C5, 0x26CE, 0x26D4, 0x26EA, 0x26F2, 0x26F3, 0x26F5, 0x26FA, 0x26FD, 0x2705,
                    0x270A, 0x270B, 0x2728, 0x274C, 0x274E, 0x2753, 0x2754, 0x2755, 0x2757, 0x2795,
                    0x2796, 0x2797, 0x27B0, 0x27BF, 0x2B1B, 0x2B1C, 0x2B50, 0x2B55,
                ) ||
                point in 0x2648..0x2653
    }
}

/** Keys the terminal sends as escape sequences. */
enum class TerminalKey {
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    PageUp,
    PageDown,
    ForwardDelete,
    Escape,
    Tab,
    Enter,
    Backspace;

    fun bytes(applicationCursor: Boolean = false): ByteArray {
        val cursor = if (applicationCursor) "\u001BO" else "\u001B["
        val text =
            when (this) {
                Up -> cursor + "A"
                Down -> cursor + "B"
                Right -> cursor + "C"
                Left -> cursor + "D"
                Home -> cursor + "H"
                End -> cursor + "F"
                PageUp -> "\u001B[5~"
                PageDown -> "\u001B[6~"
                ForwardDelete -> "\u001B[3~"
                Escape -> "\u001B"
                Tab -> "\t"
                Enter -> "\r"
                Backspace -> "\u007F"
            }
        return text.toByteArray(Charsets.UTF_8)
    }
}

/** Turns typed text into terminal input, with the Control and Alt modifiers. */
object TerminalInput {
    /** The control code for Control plus a character (`c` → 0x03), if it has one. */
    fun control(character: Char): Byte? {
        val ascii = character.code
        if (ascii > 0x7F) return null
        val code =
            when (ascii) {
                in 0x61..0x7A -> ascii - 0x60 // a–z
                in 0x40..0x5F -> ascii - 0x40 // @ A–Z [ \ ] ^ _
                0x20, 0x32 -> 0x00 // space, 2
                0x3F -> 0x7F // ?
                0x33 -> 0x1B // 3
                0x34 -> 0x1C // 4
                0x35 -> 0x1D // 5
                0x36 -> 0x1E // 6
                0x37, 0x2F -> 0x1F // 7 /
                0x38 -> 0x7F // 8
                else -> return null
            }
        return code.toByte()
    }

    /**
     * Bytes for typed text. A newline is sent as Return; Control applies to the first character and
     * Alt prefixes Escape, as terminals do for Meta.
     */
    fun bytes(text: String, control: Boolean = false, alt: Boolean = false): ByteArray {
        val output = java.io.ByteArrayOutputStream()
        val normalized = text.replace("\r\n", "\n")
        var offset = 0
        var index = 0
        while (index < normalized.length) {
            val point = normalized.codePointAt(index)
            val length = Character.charCount(point)
            if (alt && offset == 0) output.write(0x1B)
            val code = if (control && offset == 0 && length == 1) control(normalized[index]) else null
            when {
                point == '\n'.code -> output.write(0x0D)
                code != null -> output.write(code.toInt())
                else -> output.write(String(Character.toChars(point)).toByteArray(Charsets.UTF_8))
            }
            index += length
            offset += 1
        }
        return output.toByteArray()
    }

    /** Pasted text, wrapped in bracketed-paste markers when the program asked for them. */
    fun paste(text: String, bracketed: Boolean): ByteArray {
        val body = text.replace("\r\n", "\r").replace("\n", "\r").toByteArray(Charsets.UTF_8)
        return if (bracketed) "\u001B[200~".toByteArray() + body + "\u001B[201~".toByteArray() else body
    }
}
