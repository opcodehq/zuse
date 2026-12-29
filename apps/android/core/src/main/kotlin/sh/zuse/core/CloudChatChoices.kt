package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.*

/**
 * The model and permissions picked in cloud chats. A cloud computer refuses a change to a chat's
 * settings; each message carries its own instead. A pick waits here for the next message and shows
 * as the chat's until the chat's saved setting changes, here or on another device.
 */
@Serializable
data class CloudChatChoices(
    private val picks: Map<String, Map<String, Pick>> = emptyMap(),
    /** Account picks, each for the agent it signs in: with another agent's model it waits. */
    private val accounts: Map<String, AccountPick> = emptyMap(),
) {
    enum class Field(val key: String) {
        Model("model"),
        Sandbox("sandbox"),
        Harness("harness"),
    }

    /** [over] is the chat's saved setting when the pick was made; null while that wasn't known yet. */
    @Serializable data class Pick(val over: String? = null, val value: String)

    /** [over] is the chat's account when this was picked; null while that wasn't known. The server says it, a computer's own list may not. */
    @Serializable data class AccountPick(val over: String? = null, val value: String, val agent: String)

    /** What the next message uses, given the chat's saved setting. */
    fun value(field: Field, chat: String, saved: String): String {
        val pick = picks[chat]?.get(field.key)
        return if (pick != null && (pick.over == null || pick.over == saved)) pick.value else saved
    }

    fun pick(field: Field, value: String, chat: String, saved: String?): CloudChatChoices {
        val chosen = picks[chat].orEmpty().toMutableMap()
        if (value == saved) chosen.remove(field.key) else chosen[field.key] = Pick(saved, value)
        return copy(picks = if (chosen.isEmpty()) picks - chat else picks + (chat to chosen))
    }

    /**
     * Picks the account the next message runs on. [config] is the chat's saved one, when it is
     * known, and [agent] the one the account signs in.
     */
    fun pick(account: String, agent: String, chat: String, config: JsonElement?): CloudChatChoices =
        copy(
            accounts =
                if (config != null && config.account == account && payer(config) == agent) accounts - chat
                else accounts + (chat to AccountPick(config?.account, account, agent))
        )

    /** The account picked in a chat. */
    fun account(chat: String): String? = accounts[chat]?.value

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
    fun picked(chat: String): JsonObject? {
        val chosen = picks[chat].orEmpty().mapValues { it.value.value.json() }
        val account = accounts[chat]?.let { mapOf("account" to it.value.json(), "accountAgent" to it.agent.json()) }.orEmpty()
        return (chosen + account).takeIf { it.isNotEmpty() }?.let(::JsonObject)
    }

    /** Takes back everything picked in a chat. */
    fun forget(chat: String): CloudChatChoices = CloudChatChoices(picks - chat, accounts - chat)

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
        copy(
            picks = picks[from]?.let { picks + (to to it) } ?: picks,
            accounts = accounts[from]?.let { accounts + (to to it) } ?: accounts,
        )

    /** A chat's saved config with its picks. */
    fun applied(config: JsonElement, chat: String): JsonElement {
        val harness = config.text("harness").orEmpty()
        val model = config.text("model").orEmpty()
        val sandbox = config.text("sandbox").orEmpty()
        var next = config
        val pickedSandbox = value(Field.Sandbox, chat, sandbox)
        if (pickedSandbox != sandbox) next = next.setting("sandbox", pickedSandbox.json())
        val agent = agent(chat, harness, model)
        if (agent != harness to model) next = moved(next, agent.first, agent.second)
        val picked = accounts[chat] ?: return next
        val stands = picked.over == null || config.account == null || picked.over == config.account
        return if (stands && picked.agent == payer(next)) next.settingAccount(picked.value) else next
    }

    companion object {
        private fun payer(config: JsonElement): String? =
            AgentLogin.payer(config.text("harness").orEmpty(), config.text("model").orEmpty())

        /**
         * [config] on another agent or model. The cloud refuses settings the model doesn't have; the
         * account stays while the same agent's pays.
         */
        private fun moved(config: JsonElement, harness: String?, model: String?): JsonElement {
            val next =
                config.setting("harness", harness?.json() ?: JsonNull)
                    .setting("model", model?.json() ?: JsonNull)
                    .setting("reasoning", JsonNull)
                    .setting("modelOptions", obj())
            return config.account?.takeIf { payer(next) == payer(config) }?.let { next.settingAccount(it) } ?: next
        }

        /** The chat's saved [config] with what was [picked] for one message, whatever the chat runs with by now. */
        fun with(picked: JsonObject, config: JsonElement): JsonElement {
            var next = config
            picked.text("sandbox")?.let { next = next.setting("sandbox", it.json()) }
            val harness = picked.text("harness") ?: config.text("harness")
            val model = picked.text("model") ?: config.text("model")
            if (harness != config.text("harness") || model != config.text("model"))
                next = moved(next, harness, model)
            picked.text("account")?.takeIf { picked.text("accountAgent") == payer(next) }?.let { next = next.settingAccount(it) }
            picked.text("reasoning")?.let { next = next.setting("reasoning", it.json()) }
            return next
        }
    }

    /** Forgets picks made over a setting the chat no longer has. */
    fun settle(chat: String, config: JsonElement): CloudChatChoices {
        if (config !is JsonObject) return this
        return settleAccount(chat, config).settlePicks(chat, config)
    }

    private fun settleAccount(chat: String, config: JsonObject): CloudChatChoices {
        val picked = accounts[chat] ?: return this
        return when (picked.over) {
            config.account ?: return this -> this
            null -> pick(picked.value, picked.agent, chat, config)
            else -> copy(accounts = accounts - chat)
        }
    }

    private fun settlePicks(chat: String, config: JsonObject): CloudChatChoices {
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
        return copy(picks = if (kept.isEmpty()) picks - chat else picks + (chat to kept))
    }
}

/** This object with [key] set to [value]; anything but an object becomes one. */
fun JsonElement.setting(key: String, value: JsonElement): JsonElement =
    JsonObject((this as? JsonObject).orEmpty() + (key to value))
