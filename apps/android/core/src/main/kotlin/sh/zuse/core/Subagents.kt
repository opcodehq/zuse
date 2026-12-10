package sh.zuse.core

import kotlinx.serialization.json.*

/** An agent the chat's agent started to do part of its work. */
data class Subagent(
    val id: String,
    /** What it was asked to do. */
    val title: String,
    val status: Status,
    val note: String? = null,
    /** Whose it is ("claude-code", "codex"), where the chat says. */
    val provider: String? = null,
    /** Its own conversation on the host, once it has one. */
    val reference: String? = null,
) {
    enum class Status {
        Queued,
        Running,
        Done,
        Failed,
    }

    companion object {
        /** The agents a workflow has started so far. The host drops them once it is over. */
        fun workflowAgents(row: TranscriptRow): List<JsonElement> {
            val call = row.message.content.field("input")
            return if (call.text("name") == ToolPresentation.WORKFLOW)
                call.field("input").field("workflow_progress").array("agents")
            else emptyList()
        }

        /** The agent a step started, if it started one. [live] says its turn is still going. */
        fun of(row: TranscriptRow, live: Boolean): Subagent? {
            val step = ToolPresentation.step(row.message)
            if (!step.startsAgent) return null
            val content = row.message.content
            val status =
                when (content.text("subagentStatus")) {
                    "running" -> Status.Running
                    "failed" -> Status.Failed
                    "done" -> Status.Done
                    else ->
                        when {
                            row.failed -> Status.Failed
                            // A workflow is launched at once and works on.
                            !(live && workflowAgents(row).isNotEmpty()) &&
                                (content.flag("resolved") || row.result != null || !live) -> Status.Done
                            else -> Status.Running
                        }
                }
            val note = content.text("subagentTail")?.let(ToolPresentation::oneLine)?.ifEmpty { null }
            return Subagent(
                row.id,
                step.detail.ifEmpty { step.label },
                status,
                note,
                content.text("_agent"),
                content.text("subagentRef"),
            )
        }

        /** The agents to list for a step: its own, or those its running workflow started. */
        fun list(row: TranscriptRow, live: Boolean): List<Subagent> {
            val own = of(row, live) ?: return emptyList()
            val started = workflowAgents(row)
            if (own.status != Status.Running || started.isEmpty()) return listOf(own)
            return started.map { agent ->
                Subagent(
                    "${row.id}:${agent.long("index") ?: 0}",
                    ToolPresentation.oneLine(agent.text("label") ?: "Agent"),
                    when (agent.text("state")) {
                        "done" -> Status.Done
                        "failed" -> Status.Failed
                        "queued" -> Status.Queued
                        else -> Status.Running
                    },
                    agent.text("error") ?: agent.text("phaseTitle"),
                    own.provider,
                    null,
                )
            }
        }

        /** What an agent is doing now, in a few words, from the latest of its conversation. */
        fun doing(messages: List<Message>): String {
            val last = TranscriptGroup.project(messages).lastOrNull() ?: return "Thinking…"
            return when {
                last.agents -> SubagentGroup(last, live = true).title
                last.isActivity -> ToolPresentation.liveTitle(last.rows)
                last.rows.first().message.role == "assistant" -> "Writing…"
                else -> "Thinking…"
            }
        }
    }
}

/** Agents started together: one quiet line each, folded under one line once there are several. */
class SubagentGroup(group: TranscriptGroup, live: Boolean) {
    val id: String = group.id
    val agents: List<Subagent> = group.rows.flatMap { Subagent.list(it, live) }

    /** The one workflow that started them all. */
    val workflow: String? =
        group.rows.singleOrNull()?.let { row ->
            if (Subagent.workflowAgents(row).isEmpty()) null else Subagent.of(row, live)?.title
        }

    fun count(status: Subagent.Status) = agents.count { it.status == status }

    val running: Boolean
        get() = agents.any { it.status == Subagent.Status.Running || it.status == Subagent.Status.Queued }

    /** Several agents, or a workflow, fold under a header line. */
    val several: Boolean
        get() = agents.size > 1 || workflow != null

    /** "3 agents working", "2 of 3 agents finished", "3 agents finished". */
    val title: String
        get() {
            val total = agents.size
            val noun = if (total == 1) "agent" else "agents"
            val finished = count(Subagent.Status.Done) + count(Subagent.Status.Failed)
            val state =
                if (running) {
                    if (finished == 0) "$total $noun working" else "$finished of $total $noun finished"
                } else "$total $noun finished"
            return workflow?.let { "$it · $state" } ?: state
        }
}
