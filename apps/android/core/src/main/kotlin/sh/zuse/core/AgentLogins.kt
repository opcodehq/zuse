package sh.zuse.core

import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject

/**
 * A login an agent can run on: a Claude Code or Codex account saved on a computer, or an account
 * connected to the cloud. The rules are the desktop picker's (crates/ui/src/pickers/accounts.rs).
 */
data class AgentLogin(
    val id: String,
    /** The harness it signs in. */
    val agent: String,
    /** Tells it apart from the agent's other accounts. */
    val name: String,
    /** Runs the chats that name no account. */
    val active: Boolean,
    /** Connected to the cloud rather than saved on a computer. */
    val cloud: Boolean = false,
) {
    /** One or two letters that stand for it beside its agent's logo. */
    val initials: String
        get() =
            name.split(Regex("[^\\p{L}\\p{N}]+")).filter { it.isNotEmpty() }.take(2)
                .joinToString("") { it.take(1).uppercase() }

    companion object {
        /** The model option naming a chat's account. Without it the chat runs on the active one. */
        const val OPTION = "zuseAgentAccount"
        private val SAVED = listOf("claude-code", "codex")

        /** The accounts saved on the computer [rpc] reaches, or null when it doesn't say. */
        suspend fun load(rpc: RpcClient): List<AgentLogin>? {
            if (!rpc.canonical) return emptyList()
            suspend fun ask(method: String, params: JsonObject): JsonElement? =
                try {
                    rpc.call(method, params)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    null
                }
            val listed = ask("ListAgentAccounts", obj("forceUsage" to false.json())) ?: return null
            return saved(listed, ask("ListPickerLabels", obj()) ?: JsonNull)
        }

        /** [listed] is an `AgentAccountsSnapshot`; [labels] are the names given to accounts in Settings. */
        fun saved(listed: JsonElement, labels: JsonElement): List<AgentLogin> {
            val rows = listed.array("accounts").filter { it.flag("switchable") && !it.text("id").isNullOrEmpty() }
            return SAVED.flatMap { agent ->
                val own = rows.filter { it.text("harness") == agent }
                val short = own.map(::handle)
                val names = if (short.toSet().size == short.size) short else own.map(::identity)
                val shown =
                    distinct(own.zip(names) { row, name -> labels.words("$agent/${row.text("id")}") ?: name })
                own.zip(shown) { row, name -> AgentLogin(row.text("id").orEmpty(), agent, name, row.flag("active")) }
            }
        }

        private fun JsonElement.words(key: String): String? = text(key)?.trim()?.ifEmpty { null }

        private fun handle(row: JsonElement): String =
            row.words("displayName") ?: row.words("email")?.substringBefore('@')?.ifEmpty { null } ?: identity(row)

        private fun identity(row: JsonElement): String =
            row.words("email") ?: row.words("displayName") ?: row.text("id").orEmpty()

        /** Numbers the names that repeat: "API key", "API key 2". */
        private fun distinct(names: List<String>): List<String> {
            val seen = HashMap<String, Int>()
            return names.map { name ->
                val count = (seen[name] ?: 0) + 1
                seen[name] = count
                if (count == 1) name else "$name $count"
            }
        }

        internal fun connected(rows: List<Triple<String, String, String>>): List<AgentLogin> =
            rows.groupBy { it.second }.flatMap { (agent, own) ->
                own.zip(distinct(own.map { it.third })).mapIndexed { index, (row, name) ->
                    AgentLogin(row.first, agent, name, active = index == 0, cloud = true)
                }
            }

        /**
         * The agent whose account runs [model] in the cloud; null when credits pay. Zuse's own agent
         * also runs the models of a connected ChatGPT or SuperGrok plan.
         */
        fun payer(agent: String, model: String): String? =
            when {
                agent != "zuse" -> agent
                model.startsWith("chatgpt/") -> "codex"
                model.startsWith("supergrok/") -> "grok"
                else -> null
            }

        /**
         * The accounts to choose between for a model. Nothing to choose with only one, unless that
         * is not the one that was [picked].
         */
        fun choices(logins: List<AgentLogin>, agent: String, model: String, picked: String? = null): List<AgentLogin> {
            val payer = payer(agent, model)
            val own = logins.filter { it.agent == if (it.cloud) payer else agent }
            val gone = picked != null && logins.none { it.id == picked }
            return if (own.size > 1 || gone) own else emptyList()
        }

        /**
         * The account of [choices] in use: the one picked, else the active one. Null when the picked
         * one is gone. One picked for another agent is no pick here.
         */
        fun current(picked: String?, choices: List<AgentLogin>, logins: List<AgentLogin>): AgentLogin? =
            choices.firstOrNull { it.id == picked }
                ?: if (picked != null && logins.none { it.id == picked }) null else choices.firstOrNull { it.active }
    }
}

/** The account a chat's config names. */
val JsonElement.account: String?
    get() = field("modelOptions").text(AgentLogin.OPTION)

/** A chat's config with that account. */
fun JsonElement.settingAccount(id: String): JsonElement =
    setting("modelOptions", field("modelOptions").setting(AgentLogin.OPTION, id.json()))

/** The connected accounts that pay for a chat's models. An agent's first runs it when the chat names none. */
fun CloudChatModels.logins(): List<AgentLogin> =
    AgentLogin.connected(
        offers?.offers.orEmpty()
            .filter { it.usable && it.payer.kind == "connection" && !it.payer.connectionId.isNullOrEmpty() }
            .distinctBy { it.payer.connectionId }
            .map { offer ->
                val name =
                    offer.payer.label?.trim()?.ifEmpty { null }
                        ?: if (offer.payer.owner == "workspace") "Workspace" else offer.name
                Triple(offer.payer.connectionId.orEmpty(), offer.agent, name)
            }
    )

/** The accounts a new cloud chat can start on. */
fun CloudLaunchOptions.logins(): List<AgentLogin> =
    AgentLogin.connected(
        listOf("claude-code", "codex", "grok").flatMap { harness ->
            val listed = context.agentConnections.orEmpty().filter { it.agent == CloudAgent.of(harness) && it.state != "revoked" }
            connections(harness).map { row ->
                val name =
                    row.accountLabel?.trim()?.ifEmpty { null }
                        ?: if (row.method == "api-key") "API key"
                        else "Account ${listed.indexOfFirst { it.connectionId == row.connectionId } + 1}"
                Triple(row.connectionId, harness, if (row.connectionScope == "organization") "Workspace · $name" else name)
            }
        }
    )
