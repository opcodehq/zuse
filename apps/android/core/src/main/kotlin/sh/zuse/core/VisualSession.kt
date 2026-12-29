package sh.zuse.core

import kotlinx.coroutines.*
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.*

/** What a visual's computer does for it. */
interface VisualHost {
    /** The trees of a new run of the visual, until it is cancelled. */
    suspend fun open(chatId: String, visualId: String): Flow<JsonElement>

    suspend fun call(method: String, params: Map<String, JsonElement>): JsonElement
}

/** A computer over its connection. */
class RpcVisualHost(private val rpc: RpcClient) : VisualHost {
    private var device: JsonElement? = null

    private suspend fun device(): JsonElement =
        device
            ?: rpc.call("EngineInfo").let { info ->
                if (JsonPrimitive("visual-sessions-v1") !in info.array("capabilities")) throw ClientException(VisualSession.UPDATE)
                info.field("deviceId").also { device = it }
            }

    override suspend fun open(chatId: String, visualId: String) =
        rpc.stream("OpenVisual", obj("chatId" to chatId.json(), "visualId" to visualId.json(), "targetDeviceId" to device()))

    override suspend fun call(method: String, params: Map<String, JsonElement>) =
        rpc.call(method, JsonObject(params + ("targetDeviceId" to device())))
}

data class VisualState(
    val tree: VisualNode? = null,
    /** Counts the trees drawn, across runs. */
    val drawn: Int = 0,
    val error: String? = null,
    /** A control was used and its tree hasn't come. */
    val busy: Boolean = false,
    /** Where a slider was dragged to, ahead of the computer. */
    val slider: Pair<String, Double>? = null,
    val canvases: Map<String, List<VisualDrawing>> = emptyMap(),
)

/**
 * One agent visual in a chat. Its script runs on the computer, which allows only a few at a time:
 * one that just shows something is let go once its tree is here, and runs again when a control in
 * it is used. All of it belongs to [scope]'s one thread.
 */
class VisualSession(private val scope: CoroutineScope, private val chatId: String, private val visualId: String) {
    private class Run {
        var lease: String? = null
        var revision = 0L
        var job: Job? = null
        val started = System.nanoTime()
    }

    private val values = MutableStateFlow(VisualState())
    val state: StateFlow<VisualState> = values
    private var host: VisualHost? = null
    private var run: Run? = null
    private var queued: Pair<VisualNode, VisualArgument>? = null
    private val opening = Mutex()
    private val drawing = Mutex()

    /** Someone used it, so its state on the computer is worth keeping. */
    private var used = false
    var shown = false
        private set

    val running: Boolean
        get() = run != null

    /** Shows the visual through [host], or what is already here while there is none. */
    suspend fun show(host: VisualHost?) {
        shown = true
        if (this.host !== host) {
            this.host = host
            // The computer ended the run with the connection.
            stop()
            values.update { it.copy(error = null) }
        }
        if (host == null || values.value.error != null) return
        val tree = values.value.tree
        if (tree == null || tree.draws) attempt { open() }
    }

    fun hide() {
        shown = false
        if (!used) stop()
    }

    suspend fun retry() {
        stop()
        values.update { it.copy(error = null) }
        if (host != null) attempt { open() }
    }

    /** Ends the run on the computer. What it last showed stays. */
    fun stop() {
        run?.job?.cancel()
        run = null
        used = false
        queued = null
        values.update { it.copy(busy = false, slider = null) }
    }

    /** Uses the control [node] on screen. Dragging a slider sends only where it is by then. */
    fun use(node: VisualNode, argument: VisualArgument) {
        val now = values.value
        if (host == null || now.error != null || node.handler(argument) == null) return
        val slider = node.kind as? VisualKind.Slider
        if (slider != null) values.update { it.copy(slider = node.path to (argument as VisualArgument.Number).value) }
        if (now.busy) {
            if (slider != null) queued = node to argument
            return
        }
        if (slider != null && slider.value == (argument as VisualArgument.Number).value) {
            values.update { it.copy(slider = null) }
            return
        }
        values.update { it.copy(busy = true) }
        scope.launch {
            attempt {
                used = true
                open()
                val handler = values.value.tree?.at(node.path)?.takeIf { it.kind::class == node.kind::class }?.handler(argument)
                val run = run
                if (run == null || handler == null) values.update { it.copy(busy = false, slider = null) }
                // The next tree frees the controls. An answer that is lost is never asked for again:
                // the visual may have changed already.
                else host?.call("ControlVisual", run.params(handler) + ("argument" to argument.json()))
            }
        }
    }

    /** Draws a canvas at [width] points across. False once it can't be drawn. */
    suspend fun draw(node: VisualNode, width: Float, pointer: Triple<Float, Float, Boolean>?): Boolean =
        drawing.withLock {
            val canvas = node.kind as? VisualKind.Canvas ?: return false
            val run = run?.takeIf { it.lease != null } ?: return true
            val revision = run.revision
            try {
                val reply =
                    host?.call(
                        "DrawVisual",
                        run.params(canvas.draw) +
                            mapOf(
                                "width" to width.coerceIn(1f, 2048f).json(),
                                "height" to canvas.height.json(),
                                "time" to ((System.nanoTime() - run.started) / 1e9).coerceIn(0.0, 86_400.0).json(),
                                "pointer" to
                                    (pointer?.let { (x, y, down) -> obj("x" to x.json(), "y" to y.json(), "down" to down.json()) } ?: JsonNull),
                            ),
                    ) ?: return true
                if (this.run === run && run.revision == revision) {
                    val drawings = reply.array("commands").mapNotNull(VisualDrawing::parse)
                    values.update { it.copy(canvases = it.canvases + (node.path to drawings)) }
                }
                true
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // A tree that came meanwhile is drawn next; anything else would fail again.
                this.run !== run || run.revision != revision
            }
        }

    private fun Run.params(handler: Int) =
        mapOf("lease" to lease.orEmpty().json(), "revision" to revision.json(), "handler" to handler.json())

    private suspend fun attempt(work: suspend () -> Unit) {
        try {
            work()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            fail(error.message ?: "This visual couldn't be loaded.")
        }
    }

    /** Starts a run unless there is one, and waits for its first tree. */
    private suspend fun open() =
        opening.withLock {
            val host = host
            if (run != null || host == null) return@withLock
            val run = Run()
            this.run = run
            val first = CompletableDeferred<Unit>()
            run.job =
                scope.launch {
                    try {
                        host.open(chatId, visualId).collect { frame ->
                            if (this@VisualSession.run === run) receive(run, frame)
                            first.complete(Unit)
                        }
                        throw ClientException("This visual stopped on your computer.")
                    } catch (cancelled: CancellationException) {
                        first.cancel()
                        throw cancelled
                    } catch (error: Exception) {
                        if (!first.completeExceptionally(error) && this@VisualSession.run === run) fail(error.message)
                    }
                }
            try {
                first.await()
            } catch (error: Throwable) {
                if (this.run === run) this.run = null
                run.job?.cancel()
                // Stopped while it opened: whoever stopped it knows.
                if (error is CancellationException && currentCoroutineContext().isActive) return@withLock
                throw error
            }
            if (!used && values.value.tree?.draws != true && this.run === run) stop()
        }

    private fun receive(run: Run, frame: JsonElement) {
        frame.text("error")?.let { throw ClientException(it) }
        val lease = frame.text("lease")
        val revision = frame.long("revision")
        val tree = VisualNode.parse(frame.field("tree"))
        val first = run.lease == null
        if (
            frame.long("version") != 1L || lease == null || revision == null || tree == null ||
                !(first || (lease == run.lease && revision == run.revision + 1))
        )
            throw ClientException(UPDATE_PHONE)
        run.lease = lease
        run.revision = revision
        values.update {
            VisualState(
                tree,
                it.drawn + 1,
                null,
                // The first tree answers no control; the one that opened it is still to be sent.
                busy = first && it.busy,
                slider = it.slider.takeIf { first },
                canvases = it.canvases.filterKeys { path -> tree.at(path)?.kind is VisualKind.Canvas },
            )
        }
        if (first) return
        val (node, argument) = queued ?: return
        queued = null
        val now = tree.at(node.path)
        if (now != null && (now.kind as? VisualKind.Slider)?.matches(node.kind as VisualKind.Slider) == true) use(now, argument)
    }

    private fun fail(message: String?) {
        stop()
        values.update { it.copy(error = message ?: "This visual couldn't be loaded.") }
    }

    companion object {
        const val UPDATE = "Update Zuse on your computer to see this visual here."
        const val UPDATE_PHONE = "Update this app to see this visual."
        private val VisualNode.draws: Boolean
            get() = any { it.kind is VisualKind.Canvas }
    }
}

/** The visuals of the chats opened lately, so one scrolled back to is there at once. */
class VisualStore(private val scope: CoroutineScope) {
    private val sessions = LinkedHashMap<String, VisualSession>(16, .75f, true)
    private var host: Pair<RpcClient, VisualHost>? = null

    /** The one host of a connection, so a visual knows when it is still the same. */
    fun host(rpc: RpcClient?): VisualHost? {
        if (rpc == null) return null
        host?.takeIf { it.first === rpc }?.let { return it.second }
        return RpcVisualHost(rpc).also { host = rpc to it }
    }

    fun session(chatId: String, visualId: String): VisualSession {
        val session = sessions.getOrPut("$chatId|$visualId") { VisualSession(scope, chatId, visualId) }
        // The computer runs few visuals at once, for every phone and window that looks at it.
        val idle = sessions.values.filter { !it.shown && it !== session }
        idle.filter { it.running }.dropLast(1).forEach { it.stop() }
        if (sessions.size > 48) idle.firstOrNull()?.let { old -> sessions.entries.removeAll { it.value === old } }
        return session
    }
}
