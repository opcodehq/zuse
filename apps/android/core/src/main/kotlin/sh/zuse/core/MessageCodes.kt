package sh.zuse.core

/**
 * What a person reads about a message that waits, failed or was refused: the sentence for its code
 * (crates/message-trace/fixtures/codes.json, which a test holds this table to), then the code and the
 * message's reference, which is what support asks for.
 */
object MessageCodes {
    val texts: Map<String, String> =
        mapOf(
            "computer-asleep" to "Waiting for the computer to wake.",
            "computer-waking" to "The computer is waking.",
            "computer-starting" to "The computer is starting.",
            "computer-updating" to "The computer is updating.",
            "agent-updating" to "The agent is updating.",
            "computer-restarting" to "The computer is restarting.",
            "computer-recreating" to "The computer is being rebuilt.",
            "turn-running" to "Waiting for the current turn to end.",
            "earlier-message" to "Waiting for an earlier message.",
            "paused-by-person" to "The queue is paused.",
            "being-edited" to "The message is being edited.",
            "moving-to-another-computer" to "The chat is moving to another computer.",
            "computer-needs-attention" to "The computer could not start and needs attention.",
            "plan-or-credits-needed" to "A plan or more credits are needed to run this.",
            "sender-access-changed" to "Your access to this workspace changed.",
            "invalid" to "The message could not be read by the server.",
            "not-allowed" to "You are not allowed to send to this chat.",
            "conversation-unavailable" to "This chat is no longer available.",
            "model-not-offered" to "The chosen model is not available on this computer.",
            "agent-not-connected" to "The agent is not connected. Connect it and send again.",
            "file-missing" to "An attached file is no longer available. Attach it again.",
            "message-changed" to "The message changed elsewhere. Check it and try again.",
            "runtime-process-lost" to "The computer stopped while working on this.",
            "runtime-execution-replaced" to "The computer restarted while working on this.",
            "runtime_lost" to "The computer was lost while working on this.",
            "stalled" to "The agent stopped responding.",
            "stopped" to "Stop was pressed before the agent read it.",
            "harness_crash" to "The agent stopped unexpectedly.",
            "launch_asset_released" to "The files of this message are no longer stored. Send it again with its files.",
            "cloud_computer_recreate_required" to "This computer is too old to bring back. Create a new computer to continue.",
            "upload-failed" to "A file could not be uploaded.",
            "upload-expired" to "The upload took too long and has to start again.",
            "no-answer" to "The server has not answered yet. Still sending.",
            "signed-out" to "You are signed out. Sign in to send this.",
            "settings-kept" to "That model isn't available. This message ran on the chat's current one.",
        )

    /**
     * Said under a message that ran on the chat's own settings, whatever word its record gives.
     * Nothing failed: no code and no reference go with it.
     */
    val settingsKept: String = texts.getValue("settings-kept")

    /** The held reasons that clear by themselves (class `waiting` of the same table): nothing for a person to do. */
    val waiting: Set<String> =
        setOf(
            "computer-asleep",
            "computer-waking",
            "computer-starting",
            "computer-updating",
            "agent-updating",
            "computer-restarting",
            "computer-recreating",
            "turn-running",
            "earlier-message",
            "moving-to-another-computer",
        )

    /** Shaped like a code: anything else is some error's text and is never shown as one. */
    fun valid(code: String): Boolean = code.length in 1..64 && code.all { it in 'a'..'z' || it in '0'..'9' || it == '_' || it == '-' }

    /** What an open chat says once it was deleted; about no message, so with no reference. */
    val chatGone: String = "${texts.getValue("conversation-unavailable")} (conversation-unavailable)"

    /** What to quote when asking about a message whose cause is said already. */
    fun reference(code: String?, messageId: String): String =
        (if (code != null && valid(code)) "($code) " else "") + "Reference: ${CloudMessages.reference(messageId)}"

    fun text(code: String?, messageId: String): String {
        val reference = "Reference: ${CloudMessages.reference(messageId)}"
        return when {
            code == null || !valid(code) -> "Something went wrong. $reference"
            else -> "${texts[code] ?: "Something went wrong"} ($code) $reference"
        }
    }
}
