package sh.zuse.android

import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.json.*
import sh.zuse.core.*

/** Made-up usage for the debug preview, in the shape computers answer with. */
internal object UsageSamples {
    val computers =
        listOf(
            UsageComputer("sample-laptop", "MacBook Pro", ComputerState.Connected, null),
            UsageComputer("sample-studio", "Studio", ComputerState.Connected, null),
            UsageComputer("sample-office", "Office PC", ComputerState.Idle, null),
        )

    private fun summary(tokens: Double, price: Double): Map<String, JsonElement> =
        mapOf(
            "inputTokens" to (tokens * .08).toLong().json(),
            "outputTokens" to (tokens * .03).toLong().json(),
            "cacheReadTokens" to (tokens * .8).toLong().json(),
            "cacheCreationTokens" to (tokens * .07).toLong().json(),
            "reasoningTokens" to (tokens * .02).toLong().json(),
            "costUsd" to (tokens / 1e6 * price).json(),
            "costStatus" to "known".json(),
            "recordCount" to 40.json(),
            "possibleDuplicateCount" to 0.json(),
        )

    private fun groups(tokens: Double, price: Double, vararg parts: Triple<String, String, Double>) =
        JsonArray(
            parts.map { (key, label, part) ->
                JsonObject(
                    summary(tokens * part, price) +
                        mapOf(
                            "key" to key.json(),
                            "label" to label.json(),
                            "startedAt" to JsonNull,
                            "endedAt" to JsonNull,
                            "sourceIds" to JsonArray(emptyList()),
                        )
                )
            }
        )

    fun report(computer: String, period: UsagePeriod): JsonObject {
        val laptop = computer == "sample-laptop"
        val start = period.start(Instant.now(), ZoneId.systemDefault())
        val price = if (laptop) .9 else 1.3
        val days =
            (0 until period.days).mapNotNull { day ->
                val load = listOf(9, 14, 6, 21, 17, 0, 4)[(day + if (laptop) 0 else 3) % 7]
                if (load == 0) null else start.plusDays(day.toLong()).toString() to load * 1e6
            }
        val tokens = days.sumOf { it.second }
        val none = JsonArray(emptyList())
        return obj(
            "bucket" to "daily".json(),
            "generatedAt" to Instant.now().toString().json(),
            "summary" to JsonObject(summary(tokens, price)),
            "sessionCount" to (days.size * 4).json(),
            "previousSummary" to JsonObject(summary(tokens * .82, price)),
            "previousSessionCount" to (days.size * 3).json(),
            "groups" to
                JsonArray(days.flatMap { (day, load) -> groups(load, price, Triple(day, day, 1.0)) }),
            "bySource" to
                groups(tokens, price, Triple("claude", "Claude Code", .7), Triple("codex", "Codex", .3)),
            "byModel" to
                groups(
                    tokens,
                    price,
                    Triple("claude-opus-5-6", "claude-opus-5-6", .5),
                    Triple("claude-sonnet-5-6", "claude-sonnet-5-6", .2),
                    Triple("gpt-6-codex", "gpt-6-codex", .3),
                ),
            "byProject" to
                if (laptop) groups(tokens, price, Triple("/a/website", "website", .6), Triple("/a/api", "api", .4))
                else groups(tokens, price, Triple("/b/website", "website", .3), Triple("/b/billing", "billing", .7)),
            "previousBySource" to none,
            "previousByModel" to none,
            "previousByProject" to none,
            "sources" to none,
        )
    }
}
