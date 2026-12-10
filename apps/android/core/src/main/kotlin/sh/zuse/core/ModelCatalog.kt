package sh.zuse.core

import kotlinx.serialization.json.*

/** One agent a computer offers and the models it can run, from a model catalog. */
data class ModelProvider(
    val id: String,
    val name: String,
    val defaultModel: String,
    val models: List<Model>,
) {
    data class Model(
        val id: String,
        val label: String,
        val optionDescriptors: List<OptionDescriptor> = emptyList(),
    ) {
        /** The model's reasoning levels, when it has a choice of them. */
        val reasoning: OptionDescriptor?
            get() =
                optionDescriptors.firstOrNull {
                    it.kind == "select" && (it.id == "reasoning" || it.id == "effort")
                }
    }

    data class OptionDescriptor(
        val id: String,
        val kind: String,
        val defaultId: String?,
        val options: List<Option>,
    )

    data class Option(val id: String, val label: String)

    companion object {
        /**
         * Agents with at least one model they can run, by id. Each starts on its catalog default,
         * else the model marked default, else its first.
         */
        fun parse(value: JsonElement): List<ModelProvider> {
            val entries =
                value.field("providers") as? JsonObject
                    ?: throw ClientException("Invalid model catalog.")
            return entries.entries
                .sortedBy { it.key }
                .mapNotNull { (id, entry) ->
                    val models =
                        entry
                            .array("models")
                            .filter { it.field("available") != JsonPrimitive(false) }
                            .mapNotNull(::model)
                    if (models.isEmpty()) return@mapNotNull null
                    val preferred =
                        entry.text("defaultModelId")
                            ?: entry
                                .array("models")
                                .firstOrNull { it.flag("defaultModel") }
                                ?.text("id")
                    ModelProvider(
                        id,
                        entry.text("displayName") ?: id,
                        models.firstOrNull { it.id == preferred }?.id ?: models[0].id,
                        models,
                    )
                }
        }

        private fun model(value: JsonElement): Model? {
            val id = value.text("id") ?: return null
            return Model(
                id,
                value.text("label") ?: id,
                value.array("optionDescriptors").mapNotNull { descriptor ->
                    OptionDescriptor(
                        descriptor.text("id") ?: return@mapNotNull null,
                        descriptor.text("kind").orEmpty(),
                        descriptor.text("defaultId"),
                        descriptor.array("options").mapNotNull { option ->
                            val optionId = option.text("id") ?: return@mapNotNull null
                            Option(optionId, option.text("label") ?: optionId)
                        },
                    )
                },
            )
        }
    }
}

/** The engine's sandbox levels (`SandboxLevel`), labelled as on desktop. */
object AccessLevel {
    const val ASK = "workspace-write"
    const val AUTOMATIC = "auto"
    const val FULL = "danger-full-access"

    /** "Approve for me" needs an agent with its own automatic approver. */
    fun choices(harness: String): List<String> =
        if (harness in listOf("claude-code", "codex")) listOf(ASK, AUTOMATIC, FULL)
        else listOf(ASK, FULL)

    fun label(level: String): String =
        when (level) {
            AUTOMATIC -> "Approve for me"
            FULL -> "Full access"
            else -> "Ask for approval"
        }

    /** The cloud create request's `runtimeMode` (kebab-case) for an engine sandbox level. */
    fun cloudRuntimeMode(level: String): String =
        when (sandbox(level)) {
            AUTOMATIC -> "auto"
            FULL -> "full-access"
            else -> "approval-required"
        }

    /** Maps a saved choice, including modes from older app versions, to an engine level. */
    fun sandbox(mode: String): String =
        when (mode) {
            ASK,
            AUTOMATIC,
            FULL -> mode
            "full-access" -> FULL
            else -> ASK
        }
}

/** Names an agent the way the desktop does: "Sonnet 4.5", "GPT-5 Codex", "Claude Code". */
object AgentLabel {
    fun label(agent: JsonElement): String {
        val harness = agent.text("harness") ?: "agent"
        val full = agent.text("model")
        if (full.isNullOrEmpty())
            return harness.split('-').joinToString(" ") { it.replaceFirstChar(Char::uppercaseChar) }
        return model(full)
    }

    fun model(full: String): String {
        val model = full.substringAfterLast('/')
        fun title(part: String) = part.replaceFirstChar(Char::uppercaseChar)
        if (model.startsWith("claude-")) {
            val parts = model.removePrefix("claude-").split('-').filter { it.isNotEmpty() }
            val family = parts.firstOrNull() ?: return model
            val version =
                parts.drop(1).takeWhile { it.length <= 2 && it.all(Char::isDigit) }.joinToString(".")
            return if (version.isEmpty()) title(family) else "${title(family)} $version"
        }
        if (model.startsWith("gpt-")) {
            val parts = model.removePrefix("gpt-").split('-').filter { it.isNotEmpty() }
            val suffix = parts.drop(1).joinToString(" ") { title(it) }
            return "GPT-${parts.firstOrNull().orEmpty()}" + if (suffix.isEmpty()) "" else " $suffix"
        }
        return model
    }
}
