package sh.zuse.android

import android.content.Context
import android.text.InputType
import android.view.KeyEvent
import android.view.View
import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import android.view.inputmethod.InputMethodManager
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.collect
import sh.zuse.core.*

/**
 * One shell on the chat's computer: opens it (or reattaches to it), follows its output from the last
 * item seen, and sends typing in order.
 */
class TerminalSessionModel(val chatId: String, terminalId: String?, private val scope: CoroutineScope) {
    sealed interface Phase {
        data object Idle : Phase

        data object Opening : Phase

        data object Live : Phase

        data class Exited(val code: Int) : Phase

        data class Failed(val message: String) : Phase
    }

    /** The screen as drawn. Output lands in [working] and is published at most every frame. */
    var screen by mutableStateOf(TerminalScreen(60, 20))
        private set

    var phase by mutableStateOf<Phase>(Phase.Idle)
        private set

    var shell by mutableStateOf<String?>(null)
        private set

    /** Sticky modifiers from the key bar; they apply to the next key. */
    var control by mutableStateOf(false)
    var alt by mutableStateOf(false)

    var onOpened: ((TerminalSessionInfo) -> Unit)? = null

    var terminalId: String? = terminalId
        private set

    private val working = TerminalScreen(60, 20)
    private var rpc: RpcClient? = null
    private var stream: Job? = null
    private var writes: Job? = null
    private var resizing: Job? = null
    private var publishing: Job? = null

    /** Bumped when the shell restarts or closes, so input queued for one shell never reaches the next. */
    private var shellGeneration = 0
    private var lastSeq = 0L
    private var sized = false

    // MARK: Connection

    /** Follows the shell over this connection. A new connection resumes after the last output. */
    fun attach(rpc: RpcClient?) {
        rpc ?: return
        if (this.rpc === rpc && stream?.isActive == true) return
        stream?.cancel()
        this.rpc = rpc
        stream = scope.launch { run(rpc) }
    }

    private suspend fun run(rpc: RpcClient) {
        val client = TerminalClient(rpc)
        // Wait for the first layout so the shell starts at the size it is drawn at.
        repeat(20) { if (!sized) delay(50) }
        if (terminalId == null) {
            phase = Phase.Opening
            try {
                val (cols, rows) = synchronized(working) { working.cols to working.rows }
                // Not cancelled midway, so a shell the computer opened is always known and closed
                // when the pane was left meanwhile; the request ends when its connection does.
                val session = withContext(NonCancellable) { client.open(chatId, cols, rows) }
                if (!currentCoroutineContext().isActive) {
                    withContext(NonCancellable) { runCatching { client.close(session.id) } }
                    return
                }
                terminalId = session.id
                shell = session.label
                onOpened?.invoke(session)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                phase = Phase.Failed(failure.message ?: "Couldn't open a terminal.")
                return
            }
        }
        val id = terminalId ?: return
        val (cols, rows) = synchronized(working) { working.cols to working.rows }
        runCatching { client.resize(id, cols, rows) }
        var attempt = 0
        while (currentCoroutineContext().isActive) {
            try {
                if (phase != Phase.Live) phase = Phase.Live
                var exited = false
                withContext(Dispatchers.Default) {
                    client.subscribe(id, lastSeq).collect { value ->
                        val event = TerminalStreamEvent.parse(value) ?: return@collect
                        if (event.seq <= lastSeq) return@collect
                        attempt = 0
                        lastSeq = event.seq
                        when (event) {
                            is TerminalStreamEvent.Data -> {
                                val reply = synchronized(working) { working.feed(event.bytes) }
                                schedulePublish()
                                if (reply.isNotEmpty()) send(reply)
                            }
                            is TerminalStreamEvent.Exit -> {
                                publish()
                                phase = Phase.Exited(event.code)
                                exited = true
                                throw StreamDone()
                            }
                        }
                    }
                }
                if (exited) return
            } catch (_: StreamDone) {
                return
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                val message = failure.message.orEmpty().lowercase()
                if ("not found" in message || "unknown terminal" in message || "no such terminal" in message) {
                    phase = Phase.Failed("This terminal has ended.")
                    return
                }
                attempt += 1
                if (attempt > 6) {
                    phase = Phase.Failed(failure.message ?: "The terminal stopped answering.")
                    return
                }
            }
            // The stream dropped without an exit: resume after the last output.
            delay(1000L * minOf(8, 1 shl minOf(attempt, 3)))
        }
    }

    private class StreamDone : Exception()

    /** Draws at most about once a frame, so a burst of output doesn't redraw every chunk. */
    private fun schedulePublish() {
        synchronized(this) {
            if (publishing?.isActive == true) return
            publishing = scope.launch {
                delay(30)
                publish()
            }
        }
    }

    private fun publish() {
        screen = synchronized(working) { working.copy() }
    }

    /** Opens a fresh shell in place of one that ended. */
    fun restart() {
        shellGeneration += 1
        writes?.cancel()
        writes = null
        stream?.cancel()
        stream = null
        terminalId = null
        lastSeq = 0
        synchronized(working) { working.feed("\u001Bc") }
        publish()
        phase = Phase.Idle
        val rpc = rpc
        this.rpc = null
        attach(rpc)
    }

    /** Ends the shell on the computer. */
    fun close() {
        shellGeneration += 1
        writes?.cancel()
        stream?.cancel()
        resizing?.cancel()
        if (phase is Phase.Exited) return
        val id = terminalId ?: return
        val rpc = rpc ?: return
        // The pane is gone; the shell still ends.
        CoroutineScope(Dispatchers.IO).launch { runCatching { TerminalClient(rpc).close(id) } }
    }

    // MARK: Size

    /** Fits the screen to the space it is drawn in and tells the shell. */
    fun fit(cols: Int, rows: Int) {
        val c = maxOf(20, cols)
        val r = maxOf(4, rows)
        sized = true
        val changed = synchronized(working) {
            if (c == working.cols && r == working.rows) false
            else {
                working.resize(c, r)
                true
            }
        }
        if (!changed) return
        publish()
        resizing?.cancel()
        val rpc = rpc ?: return
        val id = terminalId ?: return
        resizing = scope.launch {
            delay(150)
            runCatching { TerminalClient(rpc).resize(id, c, r) }
        }
    }

    // MARK: Input

    /** Typed text, with the key bar's sticky Control and Alt applied to its first character. */
    fun type(text: String) {
        val bytes = TerminalInput.bytes(text, control, alt)
        control = false
        alt = false
        send(bytes)
    }

    fun press(key: TerminalKey, withAlt: Boolean = false) {
        val application = synchronized(working) { working.applicationCursorKeys }
        var bytes = key.bytes(application)
        if (alt || withAlt) bytes = byteArrayOf(0x1B) + bytes
        control = false
        alt = false
        send(bytes)
    }

    fun paste(text: String) {
        val bracketed = synchronized(working) { working.bracketedPaste }
        send(TerminalInput.paste(text, bracketed))
    }

    /** Writes in the order typed; keys pressed while the shell is still opening wait for it. */
    fun send(bytes: ByteArray) {
        if (bytes.isEmpty()) return
        val rpc = rpc ?: return
        scope.launch(Dispatchers.Main.immediate) {
            val previous = writes
            val generation = shellGeneration
            writes = scope.launch {
                previous?.join()
                repeat(200) {
                    if (terminalId != null) return@repeat
                    if (shellGeneration != generation) return@launch
                    delay(50)
                }
                // The shell this was typed for may have exited and been replaced while we waited.
                val id = terminalId ?: return@launch
                if (shellGeneration != generation) return@launch
                runCatching { TerminalClient(rpc).write(id, bytes) }
            }
        }
    }
}

// MARK: Drawing

/** ANSI colours tuned to read on the app's own light and dark surfaces. */
private class TerminalPalette(val dark: Boolean, val foreground: Color, val background: Color) {
    private val darkColors =
        listOf(
            Triple(.20f, .20f, .22f), Triple(1f, .45f, .42f), Triple(.55f, .81f, .38f), Triple(.90f, .75f, .42f),
            Triple(.42f, .68f, 1f), Triple(.83f, .54f, .92f), Triple(.34f, .83f, .87f), Triple(.82f, .82f, .82f),
            Triple(.45f, .45f, .48f), Triple(1f, .58f, .55f), Triple(.66f, .90f, .48f), Triple(1f, .86f, .52f),
            Triple(.58f, .78f, 1f), Triple(.90f, .66f, .98f), Triple(.52f, .92f, .95f), Triple(1f, 1f, 1f),
        )
    private val lightColors =
        listOf(
            Triple(.12f, .12f, .12f), Triple(.77f, .21f, .17f), Triple(.23f, .48f, 0f), Triple(.60f, .40f, 0f),
            Triple(0f, .40f, .84f), Triple(.54f, .25f, .72f), Triple(.04f, .50f, .55f), Triple(.43f, .43f, .43f),
            Triple(.35f, .35f, .35f), Triple(.85f, .28f, .22f), Triple(.30f, .58f, .05f), Triple(.70f, .50f, 0f),
            Triple(.10f, .50f, .92f), Triple(.64f, .35f, .82f), Triple(.10f, .60f, .65f), Triple(.60f, .60f, .60f),
        )
    private val levels = listOf(0, 95, 135, 175, 215, 255)

    fun color(color: TerminalColor): Color? =
        when (color) {
            TerminalColor.Standard -> null
            is TerminalColor.Rgb -> Color(color.red, color.green, color.blue)
            is TerminalColor.Indexed -> {
                val index = color.index
                when {
                    index < 16 -> (if (dark) darkColors else lightColors)[index].let { Color(it.first, it.second, it.third) }
                    index < 232 -> {
                        val cube = index - 16
                        Color(levels[cube / 36], levels[(cube / 6) % 6], levels[cube % 6])
                    }
                    else -> {
                        val gray = 8 + (index - 232) * 10
                        Color(gray, gray, gray)
                    }
                }
            }
        }

    fun line(runs: List<TerminalRun>): AnnotatedString = buildAnnotatedString {
        for (run in runs) {
            var fg = color(run.style.foreground) ?: foreground
            var bg = color(run.style.background)
            if (run.style.inverse) {
                val swapped = bg ?: background
                bg = fg
                fg = swapped
            }
            if (run.style.dim) fg = fg.copy(alpha = fg.alpha * .6f)
            withStyle(
                SpanStyle(
                    color = fg,
                    background = bg ?: Color.Unspecified,
                    fontWeight = if (run.style.bold) FontWeight.Bold else null,
                    fontStyle = if (run.style.italic) FontStyle.Italic else null,
                    textDecoration = if (run.style.underline) TextDecoration.Underline else null,
                )
            ) {
                append(run.text)
            }
        }
    }
}

/** A terminal pane: the shell's output, the keyboard with its key bar, and resizing to fit. */
@Composable
fun TerminalPane(model: TerminalSessionModel, rpc: RpcClient?) {
    val dark = isZuseDarkTheme()
    val background = MaterialTheme.colorScheme.background
    val palette =
        remember(dark, background) {
            TerminalPalette(dark, if (dark) Color(0xFFE6E6E6) else Color(0xFF1A1A1A), background)
        }
    val fontSize = 12.5.sp
    val textStyle = TextStyle(fontFamily = FontFamily.Monospace, fontSize = fontSize, lineHeight = 16.sp)
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current
    val cell = remember(textStyle, density) { measurer.measure("M", textStyle).size }
    var focused by remember { mutableStateOf(false) }
    var input by remember { mutableStateOf<TerminalInputView?>(null) }
    var menu by remember { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current
    LaunchedEffect(rpc) { model.attach(rpc) }
    val screen = model.screen
    val list = rememberLazyListState()
    // New output keeps the bottom in view, unless you scrolled back to read.
    LaunchedEffect(screen) {
        val last = screen.lines.lastIndex
        val shownLast = list.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: -1
        if (last >= 0 && (shownLast >= list.layoutInfo.totalItemsCount - 3 || !list.isScrollInProgress && shownLast < 0))
            list.scrollToItem(last)
    }
    Column(Modifier.fillMaxSize().background(background).imePadding()) {
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val inset = with(density) { 10.dp.toPx() }
            val widthPx = constraints.maxWidth.toFloat()
            val heightPx = constraints.maxHeight.toFloat()
            LaunchedEffect(widthPx, heightPx, cell) {
                if (widthPx > 0 && heightPx > 0 && cell.width > 0 && cell.height > 0)
                    model.fit(((widthPx - inset * 2) / cell.width).toInt(), ((heightPx - inset) / cell.height).toInt())
            }
            LazyColumn(
                state = list,
                modifier =
                    Modifier.fillMaxSize()
                        .pointerInput(Unit) {
                            detectTapGestures(
                                onTap = { input?.focus() },
                                onLongPress = { menu = true },
                            )
                        }
                        .semantics {
                            contentDescription = "Terminal"
                            stateDescription = screen.text.lines().takeLast(3).joinToString("\n")
                        },
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 5.dp),
            ) {
                items(screen.lines.size, contentType = { "line" }) { index ->
                    Text(
                        palette.line(screen.runs(index, cursor = focused || model.phase == TerminalSessionModel.Phase.Live)),
                        style = textStyle,
                        maxLines = 1,
                        softWrap = false,
                        modifier = Modifier.height(with(density) { cell.height.toDp() }),
                    )
                }
            }
            Box(Modifier.align(Alignment.TopEnd)) {
                ZuseMenu(menu, { menu = false }) {
                    MenuItem("Copy output", Icons.Outlined.ContentCopy) {
                        clipboard.setText(AnnotatedString(model.screen.text))
                    }
                    clipboard.getText()?.text?.takeIf { it.isNotEmpty() }?.let { text ->
                        MenuItem("Paste", Icons.Outlined.ContentPaste) { model.paste(text) }
                    }
                }
            }
            TerminalStatus(model, rpc, Modifier.align(Alignment.Center))
            // A hidden editor that takes the soft keyboard's and a hardware keyboard's typing.
            AndroidView(
                factory = { context ->
                    TerminalInputView(context).also {
                        it.model = model
                        it.onFocus = { has -> focused = has }
                        input = it
                    }
                },
                update = { it.model = model },
                modifier = Modifier.size(1.dp).align(Alignment.BottomStart),
            )
        }
        if (focused) TerminalKeyBar(model) { input?.unfocus() }
    }
}

@Composable
private fun TerminalStatus(model: TerminalSessionModel, rpc: RpcClient?, modifier: Modifier) {
    when (val phase = model.phase) {
        TerminalSessionModel.Phase.Opening ->
            Surface(modifier, shape = RoundedCornerShape(16.dp), tonalElevation = 3.dp, shadowElevation = 4.dp) {
                Row(Modifier.padding(16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                    CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    Text("Opening a shell…")
                }
            }
        is TerminalSessionModel.Phase.Failed ->
            Surface(modifier.widthIn(max = 320.dp), shape = RoundedCornerShape(20.dp), tonalElevation = 3.dp, shadowElevation = 4.dp) {
                Column(Modifier.padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Icon(Icons.Outlined.Terminal, null, Modifier.size(28.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text(phase.message, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = androidx.compose.ui.text.style.TextAlign.Center)
                    Button(onClick = model::restart) { Text("Start a new terminal") }
                }
            }
        is TerminalSessionModel.Phase.Exited ->
            Box(Modifier.fillMaxSize()) {
                Surface(
                    Modifier.align(Alignment.BottomCenter).padding(12.dp).fillMaxWidth(),
                    shape = RoundedCornerShape(18.dp),
                    tonalElevation = 3.dp,
                    shadowElevation = 4.dp,
                ) {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            if (phase.code == 0) "The shell exited." else "The shell exited with code ${phase.code}.",
                            Modifier.weight(1f),
                            style = MaterialTheme.typography.bodyMedium,
                        )
                        TextButton(onClick = model::restart) { Text("New terminal", fontWeight = FontWeight.SemiBold) }
                    }
                }
            }
        TerminalSessionModel.Phase.Idle ->
            if (rpc == null)
                Surface(modifier, shape = RoundedCornerShape(16.dp), tonalElevation = 3.dp) {
                    Text(
                        "Connect to your computer to use its terminal.",
                        Modifier.padding(16.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
        TerminalSessionModel.Phase.Live -> Unit
    }
}

/** Keys a phone keyboard lacks: arrows, Escape, sticky Control and Alt, Tab and the symbols shells use most. */
@Composable
private fun TerminalKeyBar(model: TerminalSessionModel, dismiss: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Row(
            Modifier.weight(1f)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.surfaceContainerHigh)
                .horizontalScroll(rememberScrollState())
                .padding(5.dp),
            horizontalArrangement = Arrangement.spacedBy(5.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            KeyIcon(Icons.AutoMirrored.Outlined.KeyboardArrowLeft, "Left") { model.press(TerminalKey.Left) }
            KeyIcon(Icons.Outlined.KeyboardArrowUp, "Up") { model.press(TerminalKey.Up) }
            KeyIcon(Icons.Outlined.KeyboardArrowDown, "Down") { model.press(TerminalKey.Down) }
            KeyIcon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, "Right") { model.press(TerminalKey.Right) }
            Key("esc", "Escape") { model.press(TerminalKey.Escape) }
            Key("ctrl", "Control", on = model.control) { model.control = !model.control }
            Key("alt", "Alt", on = model.alt) { model.alt = !model.alt }
            Key("tab", "Tab") { model.press(TerminalKey.Tab) }
            listOf("|", "~", "/", "-").forEach { symbol -> Key(symbol, symbol) { model.type(symbol) } }
        }
        Surface(
            onClick = dismiss,
            shape = CircleShape,
            color = MaterialTheme.colorScheme.surfaceContainerHigh,
            modifier = Modifier.size(46.dp),
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(Icons.Outlined.KeyboardHide, "Hide keyboard", Modifier.size(20.dp))
            }
        }
    }
}

@Composable
private fun Key(title: String, label: String, on: Boolean = false, onClick: () -> Unit) {
    Box(
        Modifier.heightIn(min = 36.dp)
            .widthIn(min = 36.dp)
            .clip(CircleShape)
            .background(if (on) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurface.copy(alpha = .08f))
            .clickable(role = Role.Button, onClick = onClick)
            .padding(horizontal = if (title.length > 1) 8.dp else 0.dp)
            .semantics {
                contentDescription = label
                if (on) selected = true
            },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            title,
            style = MaterialTheme.typography.labelLarge.copy(fontSize = 15.sp),
            color = if (on) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface,
        )
    }
}

@Composable
private fun KeyIcon(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, onClick: () -> Unit) {
    Box(
        Modifier.size(36.dp)
            .clip(CircleShape)
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .08f))
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, Modifier.size(20.dp))
    }
}

/**
 * A hidden view the soft keyboard types into. A shell wants exactly what was typed: no suggestions,
 * no autocorrect. A keyboard that composes words sends each change, so the difference goes to the
 * shell as typing and backspaces.
 */
class TerminalInputView(context: Context) : View(context) {
    var model: TerminalSessionModel? = null
    var onFocus: ((Boolean) -> Unit)? = null

    init {
        isFocusable = true
        isFocusableInTouchMode = true
    }

    fun focus() {
        requestFocus()
        imm().showSoftInput(this, 0)
    }

    fun unfocus() {
        imm().hideSoftInputFromWindow(windowToken, 0)
        clearFocus()
    }

    private fun imm() = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager

    override fun onFocusChanged(gainFocus: Boolean, direction: Int, previouslyFocusedRect: android.graphics.Rect?) {
        super.onFocusChanged(gainFocus, direction, previouslyFocusedRect)
        onFocus?.invoke(gainFocus)
    }

    override fun onDetachedFromWindow() {
        if (hasFocus()) imm().hideSoftInputFromWindow(windowToken, 0)
        super.onDetachedFromWindow()
    }

    override fun onCheckIsTextEditor() = true

    override fun onCreateInputConnection(outAttrs: EditorInfo): InputConnection {
        outAttrs.inputType =
            InputType.TYPE_CLASS_TEXT or
                InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD or
                InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        outAttrs.imeOptions =
            EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or EditorInfo.IME_ACTION_NONE
        return Connection()
    }

    private inner class Connection : BaseInputConnection(this@TerminalInputView, false) {
        /** What the keyboard is composing, already sent to the shell. */
        private var composing = ""

        private fun change(to: String) {
            val model = model ?: return
            val common = composing.commonPrefixWith(to)
            repeat(composing.codePointCount(common.length, composing.length)) { model.press(TerminalKey.Backspace) }
            val added = to.substring(common.length)
            if (added.isNotEmpty()) model.type(added)
            composing = to
        }

        override fun setComposingText(text: CharSequence?, newCursorPosition: Int): Boolean {
            change(text?.toString().orEmpty())
            return true
        }

        override fun commitText(text: CharSequence?, newCursorPosition: Int): Boolean {
            change(text?.toString().orEmpty())
            composing = ""
            return true
        }

        override fun finishComposingText(): Boolean {
            composing = ""
            return true
        }

        override fun deleteSurroundingText(beforeLength: Int, afterLength: Int): Boolean {
            val model = model ?: return true
            if (composing.isNotEmpty()) {
                change(composing.dropLast(beforeLength.coerceAtMost(composing.length)))
                return true
            }
            repeat(beforeLength.coerceAtMost(256)) { model.press(TerminalKey.Backspace) }
            repeat(afterLength.coerceAtMost(256)) { model.press(TerminalKey.ForwardDelete) }
            return true
        }

        override fun sendKeyEvent(event: KeyEvent): Boolean {
            if (event.action == KeyEvent.ACTION_DOWN) handleKey(event)
            return true
        }

        override fun performEditorAction(actionCode: Int): Boolean {
            model?.press(TerminalKey.Enter)
            return true
        }
    }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean = handleKey(event) || super.onKeyDown(keyCode, event)

    /** A hardware keyboard's arrows, Escape and Control combinations, and plain typing. */
    private fun handleKey(event: KeyEvent): Boolean {
        val model = model ?: return false
        val special =
            when (event.keyCode) {
                KeyEvent.KEYCODE_DPAD_UP -> TerminalKey.Up
                KeyEvent.KEYCODE_DPAD_DOWN -> TerminalKey.Down
                KeyEvent.KEYCODE_DPAD_LEFT -> TerminalKey.Left
                KeyEvent.KEYCODE_DPAD_RIGHT -> TerminalKey.Right
                KeyEvent.KEYCODE_ESCAPE -> TerminalKey.Escape
                KeyEvent.KEYCODE_MOVE_HOME -> TerminalKey.Home
                KeyEvent.KEYCODE_MOVE_END -> TerminalKey.End
                KeyEvent.KEYCODE_PAGE_UP -> TerminalKey.PageUp
                KeyEvent.KEYCODE_PAGE_DOWN -> TerminalKey.PageDown
                KeyEvent.KEYCODE_FORWARD_DEL -> TerminalKey.ForwardDelete
                KeyEvent.KEYCODE_TAB -> TerminalKey.Tab
                KeyEvent.KEYCODE_ENTER,
                KeyEvent.KEYCODE_NUMPAD_ENTER -> TerminalKey.Enter
                KeyEvent.KEYCODE_DEL -> TerminalKey.Backspace
                else -> null
            }
        if (special != null) {
            model.press(special, withAlt = event.isAltPressed)
            return true
        }
        if (event.isCtrlPressed) {
            val base = event.getUnicodeChar(0)
            val code = if (base > 0) TerminalInput.control(base.toChar()) else null
            if (code != null) {
                model.send(if (event.isAltPressed) byteArrayOf(0x1B, code) else byteArrayOf(code))
                return true
            }
        }
        val character = event.getUnicodeChar(event.metaState and KeyEvent.META_ALT_MASK.inv())
        if (character > 0 && character and KeyCharacterMapCombining == 0) {
            if (event.isAltPressed) model.alt = true
            model.type(String(Character.toChars(character)))
            return true
        }
        return false
    }

    private companion object {
        const val KeyCharacterMapCombining = android.view.KeyCharacterMap.COMBINING_ACCENT
    }
}
