package sh.zuse.core

import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.util.Locale
import kotlin.math.roundToInt
import kotlin.math.roundToLong
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.*

/** How far back the Usage page looks, today included. */
enum class UsagePeriod(val days: Int) {
    Week(7),
    Month(30),
    Quarter(90);

    val title: String
        get() = "$days days"

    fun start(now: Instant, zone: ZoneId): LocalDate =
        now.atZone(zone).toLocalDate().minusDays(days - 1L)

    /**
     * What a computer is asked. The phone's time zone decides where a day ends, so every computer's
     * days line up.
     */
    fun request(now: Instant, zone: ZoneId, fresh: Boolean): JsonObject =
        obj(
            "since" to start(now, zone).atStartOfDay(zone).toInstant().toString().json(),
            "timezone" to zone.id.json(),
            "forceRefresh" to fresh.json(),
        )
}

/** Tokens and their estimated cost. */
data class UsageSummary(
    val input: Long,
    val output: Long,
    val cacheRead: Long,
    val cacheWrite: Long,
    val reasoning: Long,
    /** Null when no price is known. */
    val cost: Double?,
    val costStatus: CostStatus,
) {
    enum class CostStatus {
        Known,
        Partial,
        Unknown,
    }

    val tokens: Long
        get() = input + output + cacheRead + cacheWrite + reasoning

    companion object {
        fun parse(value: JsonElement) =
            UsageSummary(
                value.long("inputTokens") ?: 0,
                value.long("outputTokens") ?: 0,
                value.long("cacheReadTokens") ?: 0,
                value.long("cacheCreationTokens") ?: 0,
                value.long("reasoningTokens") ?: 0,
                (value.field("costUsd") as? JsonPrimitive)?.doubleOrNull,
                when (value.text("costStatus")) {
                    "known" -> CostStatus.Known
                    "partial" -> CostStatus.Partial
                    else -> CostStatus.Unknown
                },
            )
    }
}

/** One day, agent, model or project. */
data class UsageGroup(val key: String, val label: String, val summary: UsageSummary) {
    companion object {
        fun parse(value: JsonElement): UsageGroup? {
            val key = value.text("key") ?: return null
            return UsageGroup(key, value.text("label") ?: key, UsageSummary.parse(value))
        }
    }
}

/** A day of the chart; one without usage is a day too. */
data class UsageDay(val date: LocalDate, val summary: UsageSummary?)

/** A computer's usage, or several computers' added up. */
data class UsageReport(
    val summary: UsageSummary,
    /** The same number of days before; null when there is nothing to compare with. */
    val previous: UsageSummary?,
    val sessions: Long,
    val agents: List<UsageGroup>,
    val models: List<UsageGroup>,
    val projects: List<UsageGroup>,
    private val days: Map<String, UsageSummary>,
) {
    /** Every day of the period, oldest first. Computers leave out the days without usage. */
    fun days(period: UsagePeriod, now: Instant, zone: ZoneId): List<UsageDay> {
        val start = period.start(now, zone)
        return List(period.days) { offset ->
            val date = start.plusDays(offset.toLong())
            UsageDay(date, days[date.toString()])
        }
    }

    companion object {
        private fun groups(value: JsonElement, key: String) =
            value.array(key).mapNotNull(UsageGroup::parse)

        /** Null for anything that isn't a usage report. */
        fun parse(value: JsonElement): UsageReport? {
            if (value.field("summary") !is JsonObject || value.field("groups") !is JsonArray)
                return null
            return UsageReport(
                UsageSummary.parse(value.field("summary")),
                (value.field("previousSummary") as? JsonObject)?.let(UsageSummary::parse),
                value.long("sessionCount") ?: 0,
                groups(value, "bySource"),
                groups(value, "byModel"),
                groups(value, "byProject"),
                groups(value, "groups").associate { it.key to it.summary },
            )
        }

        /** Several computers' answers, by device, as one: added up by the rules desktop uses. */
        suspend fun merged(answers: List<Pair<String, JsonElement>>): UsageReport {
            // One computer's answer is its own total.
            val value =
                if (answers.size < 2) answers.firstOrNull()?.second ?: JsonNull
                else
                    withContext(Dispatchers.Default) {
                        val reports =
                            answers.map { (device, report) ->
                                obj("device" to device.json(), "report" to report)
                            }
                        NativePairing.request(
                                obj("op" to "usageMerge".json(), "reports" to JsonArray(reports))
                            )
                            .field("report")
                    }
            return parse(value) ?: throw ClientException("Usage could not be read. Refresh to try again.")
        }
    }
}

/** Whether the page counts money or tokens. */
enum class UsageMeasure(val title: String) {
    Cost("Cost"),
    Tokens("Tokens");

    fun amount(summary: UsageSummary): Double =
        if (this == Cost) summary.cost ?: 0.0 else summary.tokens.toDouble()

    fun text(summary: UsageSummary): String =
        if (this == Cost) UsageFormat.money(summary.cost) else UsageFormat.tokens(summary.tokens)

    fun text(day: UsageDay): String =
        day.summary?.let(::text) ?: if (this == Cost) UsageFormat.money(0.0) else "0"

    /** Largest first; equal ones by name so they keep their places. */
    fun ranked(groups: List<UsageGroup>): List<UsageGroup> =
        groups.sortedWith(
            compareByDescending<UsageGroup> { amount(it.summary) }.thenBy { it.label }
        )
}

/** Numbers as desktop writes them: 1.2M tokens, $12.40. */
object UsageFormat {
    private val units = listOf(1e3 to "K", 1e6 to "M", 1e9 to "B", 1e12 to "T")

    fun tokens(count: Long): String {
        var unit = units.indexOfLast { count >= it.first }
        if (unit < 0) return count.toString()
        fun tenths(unit: Int) = (count * 10 / units[unit].first).roundToLong()
        // 999,960 is 1M, not 1000K.
        if (tenths(unit) >= 10_000 && unit < units.lastIndex) unit++
        val amount = tenths(unit)
        return "${amount / 10}${if (amount % 10 == 0L) "" else ".${amount % 10}"}${units[unit].second}"
    }

    fun money(amount: Double?): String =
        if (amount == null || !amount.isFinite()) "No price"
        else String.format(Locale.US, "$%,.2f", amount)

    /** "+12% vs previous 7 days"; null without anything to compare with. */
    fun change(now: Double, before: Double, period: UsagePeriod): String? {
        if (before <= 0) return null
        val percent = ((now - before) / before * 100).roundToInt()
        return "${if (percent > 0) "+" else ""}$percent% vs previous ${period.title}"
    }
}
