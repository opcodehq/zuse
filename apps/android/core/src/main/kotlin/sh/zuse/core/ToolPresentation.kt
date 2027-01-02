package sh.zuse.core

import kotlinx.serialization.json.*

enum class ToolIcon {
    Terminal,
    Read,
    Edit,
    Search,
    Web,
    Tasks,
    Plugin,
    Agent,
    Thinking,
    Other,
}

/**
 * One line of agent activity: what kind of work, and what it touched. [startsAgent] marks a call that
 * starts another agent, which the chat shows as its own line.
 */
data class ToolStep(
    val label: String,
    val detail: String,
    val icon: ToolIcon,
    val startsAgent: Boolean = false,
)

/**
 * Names work the way the desktop does (`zuse_protocol::view`), so a turn reads the same on every
 * device. Rust hosts send a typed call; legacy hosts send a tool name and its raw input.
 */
object ToolPresentation {
    /** What hosts call a script that runs several agents. */
    const val WORKFLOW = "Workflow"

    fun oneLine(text: String) = text.trim().split(Regex("\\s+")).joinToString(" ")

    private fun step(label: String, detail: String, icon: ToolIcon) =
        ToolStep(label, oneLine(detail), icon)

    private fun agent(label: String, detail: String) =
        ToolStep(label, oneLine(detail), ToolIcon.Agent, startsAgent = true)

    /** A call that starts an agent, which hosts name "Agent" or "Agent: what it's for". */
    private fun spawned(name: String): ToolStep? =
        when {
            name == "Agent" -> agent("Agent", "")
            name.startsWith("Agent: ") -> agent("Agent", name.removePrefix("Agent: "))
            else -> null
        }

    private fun JsonElement.first(vararg keys: String): String =
        keys.firstNotNullOfOrNull { text(it) }.orEmpty()

    fun step(message: Message): ToolStep {
        if (message.kind == "thinking" || message.kind == "reasoning")
            return step("Thinking", "", ToolIcon.Thinking)
        if (message.kind == "tool_result") return step("Output", "", ToolIcon.Other)
        val input = message.content.field("input")
        return if (input.text("kind") != null) typed(input)
        else named(message.content.text("tool") ?: "Tool", input)
    }

    private fun typed(call: JsonElement): ToolStep =
        when (call.text("kind")) {
            "exec" -> step("Run", call.first("command"), ToolIcon.Terminal)
            "readFile" -> step("Read", call.first("path"), ToolIcon.Read)
            "writeFile" -> step("Write", call.first("path"), ToolIcon.Edit)
            "editFile" -> step("Edit", call.first("path"), ToolIcon.Edit)
            "applyPatch" -> step("Patch", call.text("path") ?: "workspace", ToolIcon.Edit)
            "search" -> {
                val pattern = call.first("pattern")
                val path = call.text("path")
                step("Search", if (path != null) "$pattern in $path" else pattern, ToolIcon.Search)
            }
            "glob" -> step("Glob", call.first("pattern"), ToolIcon.Search)
            "webFetch" -> step("Fetch", call.first("url"), ToolIcon.Web)
            "webSearch" -> step("Web", call.first("query"), ToolIcon.Web)
            "todo" -> {
                val items = call.array("items")
                step(
                    "Todo",
                    "${items.count { it.flag("done") }}/${items.size} done",
                    ToolIcon.Tasks,
                )
            }
            "mcp" ->
                spawned(call.first("tool"))
                    ?: step("MCP", "${call.first("server")} · ${call.first("tool")}", ToolIcon.Plugin)
            else -> {
                val name = call.first("name")
                when (name) {
                    WORKFLOW ->
                        agent("Workflow", call.field("input").first("workflow_name", "name"))
                    "Wait for agents" -> step("Waited for agents", "", ToolIcon.Agent)
                    else -> spawned(name) ?: step("Tool", name, ToolIcon.Other)
                }
            }
        }

    private fun named(name: String, input: JsonElement): ToolStep {
        val path = input.first("file_path", "path")
        return when (name) {
            "Bash",
            "Run command" -> step("Run", input.first("command"), ToolIcon.Terminal)
            "Read",
            "Read file" -> step("Read", path, ToolIcon.Read)
            "Write",
            "Write file" -> step("Write", path, ToolIcon.Edit)
            "Edit",
            "MultiEdit",
            "Edit file" -> step("Edit", path, ToolIcon.Edit)
            "Grep",
            "Search files" -> step("Search", input.first("pattern"), ToolIcon.Search)
            "Glob",
            "Find files" -> step("Glob", input.first("pattern"), ToolIcon.Search)
            "WebFetch" -> step("Fetch", input.first("url"), ToolIcon.Web)
            "WebSearch" -> step("Web", input.first("query"), ToolIcon.Web)
            "TodoWrite" -> step("Todo", "", ToolIcon.Tasks)
            "Task",
            "Agent" -> agent("Agent", input.first("description"))
            else -> step("Tool", name, ToolIcon.Other)
        }
    }

    private fun plural(count: Int, one: String, many: String) =
        "$count ${if (count == 1) one else many}"

    /** What a step is, for the line that sums up a turn's work. */
    enum class Category {
        Command,
        Read,
        Write,
        Edit,
        Search,
        WebSearch,
        Fetch,
        Plan,
        Agent,
        Tool,
    }

    fun category(step: ToolStep): Category =
        when {
            step.startsAgent -> Category.Agent
            else ->
                when (step.label) {
                    "Run" -> Category.Command
                    "Read" -> Category.Read
                    "Write" -> Category.Write
                    "Edit",
                    "Patch" -> Category.Edit
                    "Search",
                    "Glob" -> Category.Search
                    "Web" -> Category.WebSearch
                    "Fetch" -> Category.Fetch
                    "Todo" -> Category.Plan
                    else -> Category.Tool
                }
        }

    /** The last part of a path, or the path when it has none. */
    fun fileName(path: String): String = path.trimEnd('/').substringAfterLast('/').ifEmpty { path }

    /** "9s", "1m 5s", "1h 0m", "1d 2h", as the desktop formats turn lengths. */
    fun duration(milliseconds: Long): String {
        val seconds = maxOf(milliseconds / 1000, 1)
        return when {
            seconds < 60 -> "${seconds}s"
            seconds < 3600 -> "${seconds / 60}m ${seconds % 60}s"
            seconds < 86_400 -> "${seconds / 3600}h ${seconds % 3600 / 60}m"
            else -> "${seconds / 86_400}d ${seconds % 86_400 / 3600}h"
        }
    }

    /** Files an edit says it changed. */
    private fun editedPaths(row: TranscriptRow): List<String> =
        row.message.content.array("diffStats").mapNotNull { it.text("path") }

    /**
     * "Read 2 files · edited calc.py · ran 2 commands": categories in order of first use, at most
     * [limit] of them. A category that touched one file names it. Failures are left to [failures]
     * so a view can colour them and keep them from truncating away.
     */
    fun summary(rows: List<TranscriptRow>, limit: Int = 3, failures: Boolean = true): String {
        val tools = rows.filter { it.message.kind == "tool_use" }
        if (tools.isEmpty()) return if (rows.any { it.isThinking }) "Thought" else "Worked"
        val order = mutableListOf<Category>()
        val counts = mutableMapOf<Category, Int>()
        val paths = mutableMapOf<Category, MutableSet<String>>()
        for (row in tools) {
            val step = step(row.message)
            var category = category(step)
            // A failed write didn't change a file, so it counts as a tool call.
            if ((category == Category.Write || category == Category.Edit) && row.failed)
                category = Category.Tool
            if (category !in order) order += category
            if (
                category in setOf(Category.Read, Category.Write, Category.Edit) &&
                    step.detail.isNotEmpty()
            ) {
                val edited = editedPaths(row)
                paths.getOrPut(category) { mutableSetOf() } += edited.ifEmpty { listOf(step.detail) }
            } else counts[category] = (counts[category] ?: 0) + 1
        }
        fun count(category: Category) = (counts[category] ?: 0) + (paths[category]?.size ?: 0)
        fun files(category: Category): String {
            val only = paths[category]
            return if (only != null && only.size == 1) fileName(only.first())
            else plural(count(category), "file", "files")
        }
        var segments =
            order.map { category ->
                val n = count(category)
                when (category) {
                    Category.Command -> "ran ${plural(n, "command", "commands")}"
                    // Reads stay a count; the files a turn changed are what you look for.
                    Category.Read -> "read ${plural(n, "file", "files")}"
                    Category.Write -> "wrote ${files(Category.Write)}"
                    Category.Edit -> "edited ${files(Category.Edit)}"
                    Category.Search -> if (n == 1) "searched once" else "searched $n times"
                    Category.WebSearch ->
                        if (n == 1) "searched the web" else "searched the web $n times"
                    Category.Fetch -> "fetched ${plural(n, "page", "pages")}"
                    Category.Plan -> "updated the plan"
                    Category.Agent -> "started ${plural(n, "agent", "agents")}"
                    Category.Tool -> "used ${plural(n, "tool", "tools")}"
                }
            }
        if (segments.size > limit) segments = segments.take(limit) + "+${segments.size - limit}"
        val failed = tools.count { it.failed }
        if (failures && failed > 0) segments = segments + "$failed failed"
        return segments.joinToString(" · ").replaceFirstChar(Char::uppercaseChar)
    }

    /** What the agent is doing right now: its newest unsettled call, else what it last did. */
    fun liveTitle(rows: List<TranscriptRow>): String {
        val current = rows.lastOrNull { it.running } ?: rows.lastOrNull()
        if (current == null || current.isThinking) return "Thinking…"
        val step = step(current.message)
        val detail = step.detail
        return when (category(step)) {
            Category.Command -> if (detail.isEmpty()) "Running command…" else "Running $detail"
            Category.Read -> if (detail.isEmpty()) "Reading files…" else "Reading ${fileName(detail)}"
            Category.Write -> if (detail.isEmpty()) "Writing files…" else "Writing ${fileName(detail)}"
            Category.Edit -> if (detail.isEmpty()) "Editing files…" else "Editing ${fileName(detail)}"
            Category.Search -> "Searching files…"
            Category.WebSearch -> "Searching the web…"
            Category.Fetch -> "Fetching page…"
            Category.Plan -> "Updating the plan…"
            Category.Agent -> "Running an agent…"
            Category.Tool ->
                when {
                    step.icon == ToolIcon.Agent -> "${step.label}…"
                    detail.isEmpty() -> "Working…"
                    else -> "Using $detail…"
                }
        }
    }

    /**
     * What an Intern is doing, in the web's words (`activityLabel` in turn-activity.ts): never a
     * tool's name or its input.
     */
    fun internDoing(groups: List<TranscriptGroup>): String {
        val last = groups.lastOrNull() ?: return "Thinking"
        if (last.agents) return if (SubagentGroup(last, live = true).running) "Delegating" else "Thinking"
        if (!last.isActivity)
            return if (last.rows.first().message.role == "assistant") "Writing" else "Thinking"
        val current = last.rows.lastOrNull { it.running } ?: return "Thinking"
        return when (category(step(current.message))) {
            Category.Command -> "Running command"
            Category.Read -> "Reading files"
            Category.Write -> "Writing files"
            Category.Edit -> "Editing files"
            Category.Search -> "Searching files"
            Category.WebSearch -> "Searching the web"
            Category.Fetch -> "Fetching page"
            Category.Agent -> "Delegating"
            Category.Plan,
            Category.Tool -> "Working"
        }
    }

    /** The work finished so far, without failures; null when there is only thought or a first step. */
    fun finished(rows: List<TranscriptRow>): String? =
        rows.filter { it.message.kind == "tool_use" && !it.running }
            .takeIf { it.isNotEmpty() }
            ?.let { summary(it, failures = false) }
}

/** A tool call joined to its output, when a host reports them separately. */
data class TranscriptRow(val message: Message, val result: Message? = null) {
    val id: String
        get() = message.id

    val isThinking: Boolean
        get() = message.kind == "thinking" || message.kind == "reasoning"

    val isActivity: Boolean
        get() = isThinking || message.kind == "tool_use" || message.kind == "tool_result"

    val failed: Boolean
        get() = message.content.flag("isError") || result?.content?.flag("isError") == true

    /** A call that starts another agent. */
    val startsAgent: Boolean
        get() = message.kind == "tool_use" && ToolPresentation.step(message).startsAgent

    /** Rust hosts mark a call resolved; legacy hosts send a separate result. */
    val running: Boolean
        get() =
            message.kind == "tool_use" &&
                result == null &&
                (message.content.field("resolved") as? JsonPrimitive)?.booleanOrNull == false
}

/**
 * Consecutive activity is one group; narrative messages stand alone. Agents started one after
 * another share a group of their own ([agents]), apart from the other work.
 */
data class TranscriptGroup(val rows: List<TranscriptRow>, val agents: Boolean = false) {
    val id: String
        get() = rows.first().id

    val isActivity: Boolean
        get() = rows.first().isActivity

    val hasRunningTool: Boolean
        get() = rows.any { it.running }

    companion object {
        /** Accounting events are metadata, not conversation. */
        private val hiddenKinds = setOf("usage", "context_usage")

        private fun key(message: Message): String? =
            message.content.text("itemId")?.let {
                "${message.content.text("parentItemId").orEmpty()}:$it"
            }

        fun project(messages: List<Message>): List<TranscriptGroup> {
            val outputs = mutableMapOf<String, IndexedValue<Message>>()
            messages.withIndex().forEach { (index, message) ->
                if (message.kind == "tool_result")
                    key(message)?.let { outputs[it] = IndexedValue(index, message) }
            }
            val paired = mutableMapOf<String, Message>()
            val consumed = mutableSetOf<String>()
            messages.withIndex().forEach { (index, message) ->
                if (message.kind != "tool_use") return@forEach
                val output = key(message)?.let { outputs[it] } ?: return@forEach
                if (output.index > index && consumed.add(output.value.id))
                    paired[message.id] = output.value
            }
            val groups = mutableListOf<TranscriptGroup>()
            var activity = mutableListOf<TranscriptRow>()
            var agents = mutableListOf<TranscriptRow>()
            fun flushAgents() {
                if (agents.isEmpty()) return
                groups += TranscriptGroup(agents, agents = true)
                agents = mutableListOf()
            }
            fun flushActivity() {
                if (activity.isEmpty()) return
                groups += TranscriptGroup(activity)
                activity = mutableListOf()
            }
            for (message in messages) {
                if (message.id in consumed || message.kind in hiddenKinds) continue
                val row = TranscriptRow(message, paired[message.id])
                when {
                    row.startsAgent -> {
                        // Agents started one after another share a place, whatever was thought in
                        // between.
                        if (agents.isEmpty() || activity.any { !it.isThinking }) {
                            flushAgents()
                            flushActivity()
                        }
                        agents += row
                    }
                    row.isActivity -> activity += row
                    else -> {
                        flushAgents()
                        flushActivity()
                        groups += TranscriptGroup(listOf(row))
                    }
                }
            }
            flushAgents()
            flushActivity()
            return groups
        }
    }
}
