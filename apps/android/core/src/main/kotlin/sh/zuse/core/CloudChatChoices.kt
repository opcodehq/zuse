package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/**
 * The model and permissions picked in cloud chats. A cloud computer refuses a change to a chat's
 * settings; each message carries its own instead. A pick waits here for the next message and shows
 * as the chat's until the chat's saved setting changes, here or on another device.
 */
@Serializable
data class CloudChatChoices(private val picks: Map<String, Map<String, Pick>> = emptyMap()) {
    enum class Field(val key: String) {
        Model("model"),
        Sandbox("sandbox"),
        Harness("harness"),
    }

    /** [over] is the chat's saved setting when the pick was made; null while that wasn't known yet. */
    @Serializable data class Pick(val over: String? = null, val value: String)

    /** What the next message uses, given the chat's saved setting. */
    fun value(field: Field, chat: String, saved: String): String {
        val pick = picks[chat]?.get(field.key)
        return if (pick != null && (pick.over == null || pick.over == saved)) pick.value else saved
    }

    fun pick(field: Field, value: String, chat: String, saved: String?): CloudChatChoices {
        val chosen = picks[chat].orEmpty().toMutableMap()
        if (value == saved) chosen.remove(field.key) else chosen[field.key] = Pick(saved, value)
        return CloudChatChoices(if (chosen.isEmpty()) picks - chat else picks + (chat to chosen))
    }

    /**
     * The agent and model the next message uses. They go together: when the chat's saved ones
     * change elsewhere, neither pick stands.
     */
    fun agent(chat: String, harness: String, model: String): Pair<String, String> {
        val pickedHarness = picks[chat]?.get(Field.Harness.key)
        val pickedModel = picks[chat]?.get(Field.Model.key)
        if (pickedHarness?.over != null && pickedHarness.over != harness) return harness to model
        if (pickedModel?.over != null && pickedModel.over != model) return harness to model
        return (pickedHarness?.value ?: harness) to (pickedModel?.value ?: model)
    }

    /** What is picked in a chat, for a message sent before the chat's saved config is known; null when nothing is. */
    fun picked(chat: String): JsonObject? = picks[chat]?.let { chosen -> JsonObject(chosen.mapValues { it.value.value.json() }) }

    /** Takes back everything picked in a chat. */
    fun forget(chat: String): CloudChatChoices = CloudChatChoices(picks - chat)

    /**
     * The chat kept its own settings when a message named [sent]: what was picked for that message
     * goes, so the chat shows what it runs with. Unchanged when another agent or model was picked
     * since.
     */
    fun drop(chat: String, sent: JsonElement): CloudChatChoices {
        val agent = listOf(Field.Harness.key, Field.Model.key).mapNotNull { key -> picks[chat]?.get(key)?.let { key to it.value } }
        return if (agent.isNotEmpty() && agent.all { (key, value) -> sent.text(key) == value }) forget(chat) else this
    }

    /** A session added to a chat starts with what is picked there. */
    fun inherit(from: String, to: String): CloudChatChoices =
        picks[from]?.let { CloudChatChoices(picks + (to to it)) } ?: this

    /** A chat's saved config with its picks. */
    fun applied(config: JsonElement, chat: String): JsonElement {
        val harness = config.text("harness").orEmpty()
        val model = config.text("model").orEmpty()
        val sandbox = config.text("sandbox").orEmpty()
        var next = config
        val pickedSandbox = value(Field.Sandbox, chat, sandbox)
        if (pickedSandbox != sandbox) next = next.setting("sandbox", pickedSandbox.json())
        val agent = agent(chat, harness, model)
        if (agent == harness to model) return next
        // The cloud refuses settings the model doesn't have.
        return next
            .setting("harness", agent.first.json())
            .setting("model", agent.second.json())
            .setting("reasoning", JsonNull)
            .setting("modelOptions", obj())
    }

    companion object {
        /** The chat's saved [config] with what was [picked] for one message, whatever the chat runs with by now. */
        fun with(picked: JsonObject, config: JsonElement): JsonElement {
            var next = config
            picked.text("sandbox")?.let { next = next.setting("sandbox", it.json()) }
            val harness = picked.text("harness") ?: config.text("harness")
            val model = picked.text("model") ?: config.text("model")
            if (harness != config.text("harness") || model != config.text("model"))
                // The cloud refuses settings the model doesn't have.
                next =
                    next.setting("harness", harness?.json() ?: JsonNull)
                        .setting("model", model?.json() ?: JsonNull)
                        .setting("reasoning", JsonNull)
                        .setting("modelOptions", obj())
            picked.text("reasoning")?.let { next = next.setting("reasoning", it.json()) }
            return next
        }
    }

    /** Forgets picks made over a setting the chat no longer has. */
    fun settle(chat: String, config: JsonElement): CloudChatChoices {
        if (config !is JsonObject) return this
        val before = picks[chat] ?: return this
        // Picked before the saved setting was known, it stands over what that turns out to be.
        val chosen =
            before.mapNotNull { (key, pick) ->
                val saved = config.text(key).orEmpty()
                if (pick.over != null) key to pick else if (pick.value == saved) null else key to pick.copy(over = saved)
            }.toMap()
        val kept = chosen.filter { (key, pick) -> pick.over == config.text(key).orEmpty() }.toMutableMap()
        val agent = listOf(Field.Harness.key, Field.Model.key)
        if (agent.any { chosen[it] != null && kept[it] == null }) agent.forEach { kept.remove(it) }
        if (kept == before) return this
        return CloudChatChoices(if (kept.isEmpty()) picks - chat else picks + (chat to kept))
    }
}

/** This object with [key] set to [value]; anything but an object becomes one. */
fun JsonElement.setting(key: String, value: JsonElement): JsonElement =
    JsonObject((this as? JsonObject).orEmpty() + (key to value))
