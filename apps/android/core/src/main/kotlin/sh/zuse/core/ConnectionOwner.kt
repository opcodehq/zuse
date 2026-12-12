package sh.zuse.core

/**
 * Decides when to open, check and replace one connection. It is the only thing that does: the app
 * reports what happens and carries out the step it gets back.
 *
 * A connection that repairs itself (a paired computer's link, which checks its own sockets and
 * moves between Wi-Fi and Tailscale) is left alone until it gives up; replacing it would throw
 * away the session it can still resume. Times are milliseconds on a monotonic clock.
 */
class ConnectionOwner {
    enum class Phase {
        Idle,
        /** An attempt is in flight. */
        Opening,
        Open,
        /** The last attempt failed or the connection ended; another attempt follows. */
        Waiting,
        /** Trying again won't help until the user does something. */
        NeedsUser,
    }

    sealed interface Step {
        /** Open a connection in place of whatever there is. */
        data object Dial : Step

        /** Give up on the attempt in flight; it has taken too long. */
        data object Abandon : Step

        /** Ask the open connection to answer within [limitMs], then call `answered` or `silent`. */
        data class Check(val limitMs: Long) : Step
    }

    var phase = Phase.Idle
        private set

    /** When to call [due] next, if nothing else happens first. */
    var wakeAt: Long? = null
        private set

    private var limit = 15_000L
    private var repairsItself = false
    private var openedAt: Long? = null
    private var misses = 0
    /** The connection has to answer the next check or be replaced. */
    private var lastChance = false
    private var foreground = true
    private var networkUp = true
    private var backoff = RetryBackoff()

    /** The user is looking at it, so retries come at most 8 seconds apart instead of 30. */
    var eager = true

    // What happened

    /** An attempt started. It is abandoned if it isn't open within [limitMs]. */
    fun opening(limitMs: Long, now: Long) {
        phase = Phase.Opening
        limit = limitMs
        wakeAt = now + limitMs
    }

    /** The attempt in flight got somewhere (a sleeping cloud computer reported it is waking). */
    fun progressed(now: Long) {
        if (phase == Phase.Opening) wakeAt = now + limit
    }

    fun opened(repairsItself: Boolean, now: Long) {
        phase = Phase.Open
        this.repairsItself = repairsItself
        openedAt = now
        misses = 0
        lastChance = false
        scheduleCheck(now)
    }

    /** A link reported whether it can resume by itself, which can change once it is open. */
    fun repairs(itself: Boolean, now: Long) {
        if (phase != Phase.Open || repairsItself == itself) return
        repairsItself = itself
        scheduleCheck(now)
    }

    /** The attempt failed, or the open connection ended. */
    fun failed(
        now: Long,
        needsUser: Boolean = false,
        jitter: Double = kotlin.random.Random.nextDouble(0.75, 1.25),
    ) {
        if (phase == Phase.Idle) return
        // One ending is often reported twice, by the connection and by what was using it.
        if (phase == Phase.Waiting && wakeAt != null && !needsUser) return
        val healthy = openedAt?.let { now - it } ?: 0L
        openedAt = null
        if (needsUser) {
            phase = Phase.NeedsUser
            wakeAt = null
            return
        }
        phase = Phase.Waiting
        val delay = backoff.nextDelay(healthy, jitter)
        wakeAt =
            if (foreground && networkUp) now + (if (eager) minOf(delay, 8_000L) else delay)
            else null
    }

    /** The connection was closed on purpose. */
    fun closed() {
        phase = Phase.Idle
        wakeAt = null
        openedAt = null
        backoff = RetryBackoff()
    }

    fun answered(now: Long) {
        if (phase != Phase.Open) return
        misses = 0
        lastChance = false
        scheduleCheck(now)
    }

    fun silent(now: Long): Step? {
        if (phase != Phase.Open || !foreground) return null
        misses += 1
        if (lastChance || misses >= 2) return Step.Dial
        scheduleCheck(now)
        return null
    }

    fun leftForeground() {
        foreground = false
        // Nothing is checked or retried behind the user's back; an attempt may still finish.
        if (phase != Phase.Opening) wakeAt = null
    }

    fun cameToForeground(): Step? {
        foreground = true
        return when (phase) {
            Phase.Idle,
            Phase.Opening -> null
            Phase.Open -> if (repairsItself) null else strictCheck()
            Phase.Waiting,
            Phase.NeedsUser -> if (networkUp) Step.Dial else null
        }
    }

    fun networkChanged(available: Boolean): Step? {
        networkUp = available
        if (!available || !foreground) {
            if (!available && phase == Phase.Waiting) wakeAt = null
            return null
        }
        return when {
            // Wi-Fi joined or Tailscale came on: a new route may answer right away.
            phase == Phase.Waiting -> Step.Dial
            phase == Phase.Open && !repairsItself -> strictCheck()
            else -> null
        }
    }

    /** [wakeAt] has come. */
    fun due(now: Long): Step? {
        val at = wakeAt ?: return null
        if (now < at) return null
        wakeAt = null
        return when (phase) {
            Phase.Opening -> {
                failed(now)
                Step.Abandon
            }
            Phase.Waiting -> Step.Dial
            Phase.Open -> Step.Check(CHECK_LIMIT_MS)
            Phase.Idle,
            Phase.NeedsUser -> null
        }
    }

    private fun strictCheck(): Step {
        lastChance = true
        wakeAt = null
        return Step.Check(RETURN_LIMIT_MS)
    }

    private fun scheduleCheck(now: Long) {
        wakeAt = if (repairsItself || !foreground) null else now + CHECK_EVERY_MS
    }

    companion object {
        /** How long an attempt may take. Reaching a computer over SSH can include signing in. */
        fun limit(slow: Boolean): Long = if (slow) 40_000L else 15_000L

        const val CHECK_EVERY_MS = 10_000L
        const val CHECK_LIMIT_MS = 5_000L
        const val RETURN_LIMIT_MS = 2_000L
    }
}
