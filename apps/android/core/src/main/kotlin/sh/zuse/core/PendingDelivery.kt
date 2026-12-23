package sh.zuse.core

import kotlinx.coroutines.CancellationException

/** What became of one try at sending a message that waits for a computer this device reaches itself. */
sealed interface PendingDelivery {
    /** Nothing was changed: it certainly wasn't sent. */
    data object NotSent : PendingDelivery

    /** Refused: certainly not sent. [attempted] says whether it was marked as tried by then. */
    data class Refused(val failure: Exception, val attempted: Boolean) : PendingDelivery

    data object Sent : PendingDelivery

    companion object {
        /**
         * One try, in the only order that never calls a message tried when it can't have left: the
         * connection is read first, then everything that can refuse without sending, and only then
         * is it saved as attempted and sent. A failure that leaves it unknown whether the message
         * arrived is thrown, with the message still marked as attempted.
         */
        suspend fun <C : Any, R> attempt(
            connection: () -> C?,
            prepare: suspend (C) -> R,
            open: () -> Boolean,
            markAttempted: suspend () -> Unit,
            send: suspend (C, R) -> Unit,
        ): PendingDelivery {
            val client = connection() ?: return NotSent
            val prepared =
                try {
                    prepare(client)
                } catch (failure: Exception) {
                    if (failure is CancellationException || RequestOutcome.uncertain(failure)) throw failure
                    return Refused(failure, attempted = false)
                }
            if (!open()) return NotSent
            markAttempted()
            try {
                send(client, prepared)
            } catch (failure: Exception) {
                if (failure is CancellationException || RequestOutcome.uncertain(failure)) throw failure
                return Refused(failure, attempted = true)
            }
            return Sent
        }
    }
}
