package sh.zuse.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CancellationException

/**
 * Whether what you write may go to the AI service behind the agent you pick. Asked the first time
 * something would be sent, and changed any time under Privacy. Callers stay on one thread (the
 * main one), so two sends at once share one question.
 */
class AIConsentGate(
    initial: Boolean,
    private val persist: (Boolean) -> Unit,
    private val present: suspend () -> Boolean,
) {
    var allowed: Boolean = initial
        set(value) {
            field = value
            persist(value)
        }

    /** Turned down since the app opened, so nothing already waiting asks again by itself. */
    var declined = false
        private set

    private var asking: CompletableDeferred<Boolean>? = null

    /** Asks unless already allowed. */
    suspend fun request(): Boolean {
        if (allowed) return true
        asking?.let { return it.await() }
        val question = CompletableDeferred<Boolean>()
        asking = question
        val answer =
            try {
                present()
            } catch (cancelled: CancellationException) {
                asking = null
                question.complete(false)
                throw cancelled
            }
        asking = null
        declined = !answer
        if (answer) allowed = true
        question.complete(answer)
        return answer
    }

    /** [request], for callers that report why nothing was sent. */
    suspend fun require() {
        if (!request()) throw ClientException(REQUIRED)
    }

    /**
     * Whether waiting messages may go out. They ask once by themselves; a retry always asks, and
     * nothing asks when there is nothing waiting.
     */
    suspend fun allowsFlush(retry: Boolean, queued: Boolean): Boolean {
        if (allowed) return true
        if (!retry && (declined || !queued)) return false
        return request()
    }

    companion object {
        const val KEY = "ai.sharing.allowed"
        const val REQUIRED = "To send this, allow sharing with AI services."
    }
}
