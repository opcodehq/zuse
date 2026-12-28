package sh.zuse.core

import java.net.URI
import kotlin.math.roundToInt
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.longOrNull

/**
 * A widget an agent made for the Home Screen (`zuse_protocol::phone_widgets`): a described layout,
 * never code.
 */
data class AgentWidget(
    val id: String,
    val title: String,
    val items: List<Item>,
    /** The chat that last saved it. */
    val chatId: String,
    /** Milliseconds since 1970. */
    val updatedAt: Long,
) {
    enum class Tone { Neutral, Good, Warn, Bad }

    enum class Style { Title, Body, Caption }

    data class Entry(
        val text: String,
        val detail: String? = null,
        /** Draws a checkbox. */
        val done: Boolean? = null,
        val link: String? = null,
        val tone: Tone = Tone.Neutral,
    )

    sealed interface Item {
        data class Words(val text: String, val style: Style = Style.Body, val tone: Tone = Tone.Neutral) : Item

        data class Number(val value: String, val label: String, val tone: Tone = Tone.Neutral) : Item

        /** [value] goes from 0 to 1; [text] says it in words. */
        data class Gauge(val label: String, val value: Double, val text: String, val tone: Tone = Tone.Neutral) : Item

        data class Entries(val entries: List<Entry>) : Item

        /** Opens the chat without a link. */
        data class Button(val label: String, val link: String? = null) : Item

        data class Row(val items: List<Item>) : Item
    }

    /** Whether one of its buttons or entries opens [link]. */
    fun opens(link: String): Boolean {
        fun Item.opens(): Boolean =
            when (this) {
                is Item.Button -> this.link == link
                is Item.Entries -> entries.any { it.link == link }
                is Item.Row -> items.any { it.opens() }
                is Item.Words, is Item.Number, is Item.Gauge -> false
            }
        return items.any { it.opens() }
    }

    companion object {
        /** Leaves out what this version doesn't know. Null when it isn't a widget at all. */
        fun read(json: JsonElement): AgentWidget? {
            return AgentWidget(
                id = json.string("id") ?: return null,
                title = json.string("title") ?: return null,
                items = json.known("items", ::item) ?: return null,
                chatId = json.string("chatId") ?: return null,
                updatedAt = (json.field("updatedAt") as? JsonPrimitive)?.longOrNull ?: return null,
            )
        }

        /** The widget a chat shows as a card: a UI block that is one `PhoneWidget("…")`. */
        fun card(spec: String): JsonObject? {
            val block = spec.trim()
            if (!block.startsWith(CARD) || !block.endsWith(")")) return null
            return runCatching {
                    val quoted = WireJson.parseToJsonElement(block.substring(CARD.length, block.length - 1)) as JsonPrimitive
                    WireJson.parseToJsonElement(quoted.content) as JsonObject
                }
                .getOrNull()
        }

        private const val CARD = "root = PhoneWidget("

        private fun item(json: JsonElement): Item? {
            return when (json.string("type")) {
                "text" -> Item.Words(json.string("text") ?: return null, json.choice("style", Style.Body), json.tone())
                "number" ->
                    Item.Number(json.string("value") ?: return null, json.string("label") ?: return null, json.tone())
                "gauge" -> {
                    val value = (json.field("value") as? JsonPrimitive)?.doubleOrNull?.coerceIn(0.0, 1.0) ?: return null
                    Item.Gauge(
                        json.string("label") ?: return null,
                        value,
                        json.string("text") ?: "${(value * 100).roundToInt()}%",
                        json.tone(),
                    )
                }
                "list" -> Item.Entries(json.known("items", ::entry) ?: return null)
                "button" -> Item.Button(json.string("label") ?: return null, json.link())
                "row" -> Item.Row(json.known("items", ::item) ?: return null)
                else -> null
            }
        }

        private fun entry(json: JsonElement): Entry? {
            return Entry(
                json.string("text") ?: return null,
                json.string("detail"),
                (json.field("done") as? JsonPrimitive)?.booleanOrNull,
                json.link(),
                json.tone(),
            )
        }

        private fun JsonElement.string(key: String): String? =
            (field(key) as? JsonPrimitive)?.takeIf { it.isString }?.content

        private fun <T> JsonElement.known(key: String, read: (JsonElement) -> T?): List<T>? =
            (field(key) as? JsonArray)?.mapNotNull(read)

        private inline fun <reified T : Enum<T>> JsonElement.choice(key: String, plain: T): T =
            enumValues<T>().firstOrNull { it.name.lowercase() == string(key) } ?: plain

        private fun JsonElement.tone(): Tone = choice("tone", Tone.Neutral)

        /** Only whole https addresses: they open in the browser. */
        private fun JsonElement.link(): String? =
            string("link")?.takeIf { text ->
                val address = runCatching { URI(text) }.getOrNull()
                address?.scheme.equals("https", ignoreCase = true) && !address?.rawAuthority.isNullOrEmpty()
            }
    }
}
