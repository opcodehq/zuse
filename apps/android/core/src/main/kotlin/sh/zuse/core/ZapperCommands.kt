package sh.zuse.core

import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.serialization.json.*

/**
 * One `ZapperCommand` envelope. Its ID is minted once by the caller and reused verbatim for every
 * retry, so the engine's receipt makes an ambiguous retry idempotent. A changed action always needs a
 * new envelope: reusing an ID with different input fails.
 */
data class ZapperCommand(
    val zapperId: String,
    val expectedRevision: Int?,
    val action: ZapperAction,
    val commandId: String = UUID.randomUUID().toString().lowercase(),
) {
    val payload: JsonObject
        get() =
            obj(
                "commandId" to commandId.json(),
                "zapperId" to zapperId.json(),
                "action" to action.json,
                "expectedRevision" to expectedRevision?.json(),
            )
}

sealed class ZapperCommandError(val detail: String, message: String) : ClientException(message) {
    /**
     * The Zapper changed after the revision the command was based on. Nothing was written; act again
     * on the refreshed state with a new command.
     */
    class StaleRevision(detail: String) :
        ZapperCommandError(
            detail,
            "This Zapper changed while you were looking at it. Check the latest state and try again.",
        )

    /** The engine definitely refused the command. Nothing was written. */
    class Rejected(detail: String) : ZapperCommandError(detail, readable(detail))

    /** The request or its answer was lost. It may have been applied; resend the same envelope. */
    class Unconfirmed(detail: String) :
        ZapperCommandError(detail, "Couldn’t confirm the change. Your computer may already have applied it.")

    companion object {
        /** Engine messages are written for agents; keep the first sentence and capitalize it. */
        fun readable(message: String): String {
            val sentence = message.trim().substringBefore(":")
            if (sentence.isEmpty()) return "The Zapper refused this change."
            val text = sentence.replaceFirstChar { it.uppercase() }
            return if (text.endsWith(".")) text else "$text."
        }
    }
}

object ZapperCommands {
    /** Mirrors `command_outcome_unknown` in the Rust protocol, plus the client's connection failures. */
    fun outcomeUnknown(error: Throwable): Boolean = CommandOutcome.unknown(error)

    fun classify(error: Throwable): ZapperCommandError {
        if (error is ZapperCommandError) return error
        val message = error.message.orEmpty()
        if (outcomeUnknown(error)) return ZapperCommandError.Unconfirmed(message)
        if ("revision conflict" in message.lowercase()) return ZapperCommandError.StaleRevision(message)
        return ZapperCommandError.Rejected(message)
    }

    /**
     * Sends [command], retrying the identical envelope while the outcome is unknown. Returns the
     * Zapper after the command (`null` after `delete`, or when the reply can't be read: it was
     * applied and the watch stream catches up).
     */
    suspend fun send(
        command: ZapperCommand,
        attempts: Int = 3,
        backoff: (Int) -> Long = { 400L * (1 shl minOf(it, 4)) },
        call: suspend (String, JsonObject) -> JsonElement,
    ): Zapper? {
        val payload = command.payload
        var attempt = 0
        while (true) {
            try {
                val result = call("ZapperCommand", payload)
                if (result is JsonNull) return null
                return Zapper.from(result)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val failure = classify(error)
                attempt += 1
                if (failure !is ZapperCommandError.Unconfirmed || attempt >= attempts) throw failure
                delay(backoff(attempt))
            }
        }
    }
}
