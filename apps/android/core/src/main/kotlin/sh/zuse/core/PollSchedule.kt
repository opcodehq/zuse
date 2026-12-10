package sh.zuse.core

/** Background refresh cadence for cloud state: quick while something is changing, slower while idle. */
object PollSchedule {
    /** Doubling delay for the nth consecutive quiet poll, capped. */
    fun backoff(attempt: Int, initialMillis: Long, maxMillis: Long): Long =
        (initialMillis shl attempt.coerceIn(0, 16)).coerceAtMost(maxMillis)
}
