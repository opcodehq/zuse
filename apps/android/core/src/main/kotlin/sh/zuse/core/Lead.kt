package sh.zuse.core

import kotlinx.serialization.json.*

// The lead: the one Intern per computer that answers the owner's own chats when they stop. Mirrored
// from `crates/protocol/src/lead.rs`.

enum class LeadMode(val wire: String, val label: String, val note: String) {
    Ask("ask", "Ask first", "You send every reply"),
    Auto("auto", "Auto", "Asks only when unsure"),
    Off("off", "Off", "Leaves your chats alone");

    companion object {
        fun wire(value: String?): LeadMode? = entries.firstOrNull { it.wire == value }
    }
}

/** A picture a chat's agent made. [reply] picks this one, when the pictures are versions to choose from. */
data class LeadImage(val name: String, val path: String, val reply: String? = null) {
    companion object {
        fun from(value: JsonElement): LeadImage? {
            return LeadImage(value.text("name") ?: return null, value.text("path") ?: return null, value.text("reply"))
        }
    }
}

/** A stopped chat, what it needs, and what the lead would answer. */
data class LeadCase(
    val id: String,
    val chatId: String,
    val title: String,
    val ask: String,
    val images: List<LeadImage> = emptyList(),
    val reply: String,
    /** Unix milliseconds. */
    val stoppedAt: Long,
) {
    /** What the card suggests with this picture on top. */
    fun suggestion(image: Int): String = images.getOrNull(image)?.reply ?: reply

    companion object {
        fun from(value: JsonElement): LeadCase? {
            return LeadCase(
                id = value.text("id") ?: return null,
                chatId = value.text("chatId") ?: return null,
                title = value.text("title") ?: return null,
                ask = value.text("ask") ?: return null,
                images = value.array("images").mapNotNull(LeadImage::from),
                reply = value.text("reply") ?: return null,
                stoppedAt = (value.field("stoppedAt") as? JsonPrimitive)?.longOrNull ?: return null,
            )
        }
    }
}

data class Lead(val mode: LeadMode, val cases: List<LeadCase> = emptyList()) {
    companion object {
        /** Advertised in `EngineInfo.capabilities` by computers that can run one. */
        const val CAPABILITY = "lead-v1"

        /** The Intern every client means by the lead. The engine makes it the first time its mode is set. */
        const val INTERN_ID = "lead"

        val avatar = InternAvatar("hex", "violet")

        fun from(value: JsonElement): Lead? {
            // Longest waiting first, so nothing sinks to the bottom.
            return Lead(
                LeadMode.wire(value.text("mode")) ?: return null,
                value.array("cases").mapNotNull(LeadCase::from).sortedBy { it.stoppedAt },
            )
        }

        /**
         * What the lead was told about shows as cards, so the message that told it draws nothing. Its
         * answers in other chats carry no source, and show.
         */
        fun isNotice(source: JsonElement): Boolean {
            if (source.text("_tag") !in listOf("intern", "zapper", "zot") || source.flag("typed")) return false
            val sender = source.field("sender")
            return listOf("internId", "zapperId", "zotId").any { sender.text(it) == INTERN_ID }
        }
    }
}

/** What the owner tells the lead. Internally tagged by `kind`. */
sealed interface LeadCommand {
    data class SetMode(val mode: LeadMode) : LeadCommand

    data class Send(val caseId: String, val text: String) : LeadCommand

    data class Skip(val caseId: String) : LeadCommand

    val json: JsonObject
        get() =
            when (this) {
                is SetMode -> obj("kind" to "setMode".json(), "mode" to mode.wire.json())
                is Send -> obj("kind" to "send".json(), "caseId" to caseId.json(), "text" to text.json())
                is Skip -> obj("kind" to "skip".json(), "caseId" to caseId.json())
            }
}
