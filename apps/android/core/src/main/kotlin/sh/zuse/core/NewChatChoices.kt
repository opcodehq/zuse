package sh.zuse.core

import kotlinx.serialization.Serializable

/**
 * What new chats were last started with, so the next one starts the same way whichever computer it
 * runs on. Everything is checked against what that computer offers before it is used. Missing
 * fields keep their defaults, so a later version's choices still load.
 */
@Serializable
data class NewChatChoices(
    /** Whether the last chat was started on a cloud computer. */
    val cloud: Boolean = false,
    /** The engine's access level ([AccessLevel]), or null when it was never changed. */
    val access: String? = null,
    /** Whether chats on a computer start in a worktree of their own. */
    val freshWorktree: Boolean = false,
    /** The cloud computer size. */
    val size: String? = null,
    val agent: String? = null,
    private val models: Map<String, String> = emptyMap(),
    private val options: Map<String, Map<String, String>> = emptyMap(),
    private val projects: Map<String, String> = emptyMap(),
    /** The last repository, as [RepositorySpelling.key]: the same one is picked on any computer. */
    private val repository: String? = null,
    /** The account last picked for each agent, by where its accounts are: `place/agent`. */
    private val accounts: Map<String, String> = emptyMap(),
) {
    /** The model last used, for a label before a computer's catalog has loaded. */
    val model: String?
        get() = agent?.let { models[it] }

    fun pick(agent: String, model: String) = copy(agent = agent, models = models + (agent to model))

    fun pick(options: Map<String, String>, agent: String, model: String) =
        copy(options = this.options + ("$agent/$model" to options))

    fun account(agent: String, place: String): String? = accounts["$place/$agent"]

    fun pick(login: AgentLogin, place: String) = copy(accounts = accounts + ("$place/${login.agent}" to login.id))

    /** The agent to start with: the last one while [usable], else the first usable, else the first. */
    fun agent(catalog: List<ModelProvider>, usable: (String) -> Boolean = { true }): ModelProvider? {
        val usableAgents = catalog.filter { usable(it.id) }
        return usableAgents.firstOrNull { it.id == agent } ?: usableAgents.firstOrNull() ?: catalog.firstOrNull()
    }

    /** The model last used with this agent while it is still offered, else its default. */
    fun model(provider: ModelProvider): String {
        val last = models[provider.id]
        return provider.models.firstOrNull { it.id == last }?.id ?: provider.defaultModel
    }

    /** The reasoning last used with this model, dropping levels it no longer has. */
    fun options(provider: ModelProvider, model: String): Map<String, String> {
        val descriptors = provider.models.firstOrNull { it.id == model }?.optionDescriptors.orEmpty()
        return options["${provider.id}/$model"].orEmpty().filter { (key, value) ->
            descriptors.any { descriptor ->
                descriptor.id == key && descriptor.options.any { it.id == value }
            }
        }
    }

    fun pick(project: String, repository: String?, place: String) =
        copy(projects = projects + (place to project), repository = repository?.let(RepositorySpelling::key))

    /** The last repository where this place has it, else the last project picked here. */
    fun project(projects: List<Pair<String, String?>>, place: String): String? {
        if (repository != null) {
            val same = projects.filter { it.second?.let(RepositorySpelling::key) == repository }
            // Several checkouts of it: the one picked here last.
            (same.firstOrNull { it.first == this.projects[place] } ?: same.firstOrNull())?.let {
                return it.first
            }
        }
        return projects.firstOrNull { it.first == this.projects[place] }?.first
    }

    /** `owner/repo` of the last repository, while the place's list is still loading. */
    val repositoryName: String?
        get() = repository?.let(RepositorySpelling::ownerAndName)

    companion object {
        /** The place name cloud chats remember their repository under; computers use their own key. */
        const val CLOUD_PLACE = "cloud"
    }
}

/**
 * How pickers name repositories, by the rule every client follows (`repository_labels` in
 * crates/protocol): `owner/repo`, then the project's own name in brackets where another reads the
 * same, or its path where that is the same too.
 */
object RepositoryNames {
    data class Entry(val name: String, val repository: String?, val path: String? = null)

    fun labels(entries: List<Entry>): List<String> {
        val full = entries.map { it.repository?.let(RepositorySpelling::ownerAndName) ?: it.name }
        val twins =
            full.zip(entries).groupBy({ it.first.lowercase() }, { it.second.name.lowercase() })
        return entries.zip(full).map { (entry, label) ->
            val names = twins[label.lowercase()].orEmpty()
            if (names.size <= 1) return@map label
            val own = entry.name.lowercase()
            val clear = own != label.lowercase() && names.count { it == own } == 1
            (if (clear) entry.name else entry.path)?.let { "$label ($it)" } ?: label
        }
    }
}
