package sh.zuse.core

import kotlinx.coroutines.flow.Flow
import kotlinx.serialization.json.*

/** An open shell on the chat's computer (`OpenTerminal` and `ListTerminals`). */
data class TerminalSessionInfo(val id: String, val cwd: String = "", val shell: String = "") {
    /** `zsh` for a shell the computer reports as `zsh` or a build-stamped `zsh-1a2b3c4d`. */
    val label: String
        get() {
            val parts = shell.split('-')
            val last = parts.lastOrNull().orEmpty()
            if (parts.size > 1 && last.length >= 8 && last.all { it.isDigit() || it.lowercaseChar() in 'a'..'f' })
                return parts.dropLast(1).joinToString("-")
            return shell.ifEmpty { "Terminal" }
        }

    companion object {
        fun parse(value: JsonElement): TerminalSessionInfo? {
            val id = value.text("id") ?: return null
            return TerminalSessionInfo(id, value.text("cwd").orEmpty(), value.text("shell").orEmpty())
        }
    }
}

/** One `SubscribeTerminal` item. */
sealed interface TerminalStreamEvent {
    val seq: Long

    class Data(override val seq: Long, val bytes: ByteArray) : TerminalStreamEvent

    data class Exit(override val seq: Long, val code: Int, val signal: String?) : TerminalStreamEvent

    companion object {
        fun parse(value: JsonElement): TerminalStreamEvent? {
            val seq = value.long("seq")?.takeIf { it >= 0 } ?: return null
            return when (value.text("type")) {
                "data" -> {
                    val encoded = value.text("data") ?: return null
                    val bytes = runCatching { java.util.Base64.getDecoder().decode(encoded) }.getOrNull() ?: return null
                    Data(seq, bytes)
                }
                "exit" -> Exit(seq, value.long("exitCode")?.toInt() ?: 0, value.text("signal"))
                else -> null
            }
        }
    }
}

/** The engine's terminal methods. */
class TerminalClient(private val rpc: RpcClient) {
    suspend fun list(chatId: String): List<TerminalSessionInfo> =
        (rpc.call("ListTerminals", obj("chatId" to chatId.json())) as? JsonArray)
            .orEmpty()
            .mapNotNull(TerminalSessionInfo::parse)

    /** Opens a shell in the chat's folder. */
    suspend fun open(chatId: String, cols: Int, rows: Int): TerminalSessionInfo =
        TerminalSessionInfo.parse(
            rpc.call("OpenTerminal", obj("chatId" to chatId.json(), "cols" to cols.json(), "rows" to rows.json()))
        ) ?: throw ClientException("The computer didn't open a terminal.")

    /**
     * Output after [afterSeq]: what was missed first, then live. A quiet shell sends nothing, so the
     * stream has no first-item deadline.
     */
    fun subscribe(terminalId: String, afterSeq: Long): Flow<JsonElement> =
        rpc.stream("SubscribeTerminal", obj("terminalId" to terminalId.json(), "afterSeq" to afterSeq.json()))

    suspend fun write(terminalId: String, bytes: ByteArray) {
        rpc.call(
            "WriteTerminal",
            obj("terminalId" to terminalId.json(), "data" to java.util.Base64.getEncoder().encodeToString(bytes).json()),
        )
    }

    suspend fun resize(terminalId: String, cols: Int, rows: Int) {
        rpc.call("ResizeTerminal", obj("terminalId" to terminalId.json(), "cols" to cols.json(), "rows" to rows.json()))
    }

    suspend fun close(terminalId: String) {
        rpc.call("CloseTerminal", obj("terminalId" to terminalId.json()))
    }
}
