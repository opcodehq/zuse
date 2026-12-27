package sh.zuse.core

import java.time.Instant
import java.time.ZoneId
import kotlin.test.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonNull

class UsageTests {
    private val now = Instant.parse("2026-12-27T03:00:00Z")
    private val newYork = ZoneId.of("America/New_York")
    private val report =
        WireJson.parseToJsonElement(
            """{"summary":{"inputTokens":10,"outputTokens":5,"costUsd":null,"costStatus":"unknown"},
            "previousSummary":null,"sessionCount":2,"bySource":[],"byProject":[],
            "groups":[{"key":"2026-12-25","label":"2026-12-25","inputTokens":15,"costUsd":1.5}],
            "byModel":[{"key":"b","label":"b","inputTokens":9},{"key":"a","label":"a","inputTokens":9},
            {"key":"c","label":"c","inputTokens":1,"costUsd":2}]}"""
        )

    @Test
    fun daysFollowThePhonesTimeZoneAndIncludeQuietOnes() {
        // Still the 26th in New York.
        assertEquals(
            "2026-12-20T05:00:00Z",
            UsagePeriod.Week.request(now, newYork, false).text("since"),
        )
        val days = UsageReport.parse(report)!!.days(UsagePeriod.Week, now, newYork)
        assertEquals("2026-12-20", days.first().date.toString())
        assertEquals("2026-12-26", days.last().date.toString())
        assertEquals(listOf(15L), days.mapNotNull { it.summary?.tokens })
        assertEquals("$1.50", UsageMeasure.Cost.text(days[5]))
        assertEquals("$0.00", UsageMeasure.Cost.text(days[6]))
    }

    @Test
    fun ranksByWhatIsShown() {
        val models = UsageReport.parse(report)!!.models
        assertEquals("abc", UsageMeasure.Tokens.ranked(models).joinToString("") { it.key })
        assertEquals("cab", UsageMeasure.Cost.ranked(models).joinToString("") { it.key })
    }

    @Test
    fun writesNumbersLikeDesktop() {
        assertEquals("999", UsageFormat.tokens(999))
        assertEquals("1.2K", UsageFormat.tokens(1_234))
        assertEquals("1M", UsageFormat.tokens(999_960))
        assertEquals("$1,234.50", UsageFormat.money(1234.5))
        assertEquals("No price", UsageFormat.money(null))
        assertEquals("+50% vs previous 7 days", UsageFormat.change(3.0, 2.0, UsagePeriod.Week))
        assertNull(UsageFormat.change(3.0, 0.0, UsagePeriod.Week))
    }

    @Test
    fun refusesAnythingButAReport(): Unit = runBlocking {
        assertEquals(15, UsageReport.merged(listOf("laptop" to report)).summary.tokens)
        assertFailsWith<ClientException> { UsageReport.merged(listOf("laptop" to JsonNull)) }
    }
}
