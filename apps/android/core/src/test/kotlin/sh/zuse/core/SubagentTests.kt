package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class SubagentTests {
    private fun tool(id: String, name: String, status: String? = null, resolved: Boolean = true): String {
        val call =
            if (name.startsWith("Agent")) """{"kind":"unknown","name":"$name","input":{"model":"opus"}}"""
            else """{"kind":"exec","command":"$name"}"""
        val agent = status?.let { ""","subagentStatus":"$it","subagentRef":"c--sub--$id"""" } ?: ""
        return """{"id":"$id","kind":"tool","call":$call,"resolved":$resolved,"isError":false$agent}"""
    }

    private fun groups(parts: List<String>): List<TranscriptGroup> {
        val fold = CanonicalTranscript()
        fold.apply(
            Json.parseToJsonElement(
                """{"reset":[{"id":"e","role":"assistant","status":"streaming","createdAt":1,"parts":[${parts.joinToString(",")}]}]}"""
            )
        )
        return TranscriptGroup.project(fold.messages("c"))
    }

    @Test
    fun `agents started together share a line apart from other work`() {
        val working =
            groups(
                listOf(
                    tool("x", "ls"),
                    tool("a", "Agent: Look at the server", "done"),
                    """{"id":"t","kind":"reasoning","text":"And the app."}""",
                    tool("b", "Agent: Look at the app", "running"),
                    tool("y", "pwd", resolved = false),
                )
            )
        assertEquals(listOf("e:x", "e:a", "e:t"), working.map { it.id })
        assertEquals(listOf(false, true, false), working.map { it.agents })
        val card = SubagentGroup(working[1], live = true)
        assertEquals(listOf("Look at the server", "Look at the app"), card.agents.map { it.title })
        assertEquals(listOf(Subagent.Status.Done, Subagent.Status.Running), card.agents.map { it.status })
        assertEquals("c--sub--b", card.agents[1].reference)
        assertEquals("1 of 2 agents finished", card.title)
        assertTrue(card.several)

        val done = SubagentGroup(groups(listOf(tool("a", "Agent", "done"))).single(), live = true)
        assertEquals(listOf("Agent"), done.agents.map { it.title })
        assertFalse(done.running)
        assertFalse(done.several)
    }

    @Test
    fun `a running workflow lists its agents`() {
        val group =
            groups(
                    listOf(
                        """{"id":"w","kind":"tool","resolved":true,"isError":false,"subagentStatus":"running","call":
                        {"kind":"unknown","name":"Workflow","input":{"workflow_name":"review","workflow_progress":
                        {"phases":[],"agents":[{"index":1,"label":"bugs","state":"done"},
                        {"index":2,"label":"speed","state":"queued"}]}}}}"""
                    )
                )
                .single()
        val card = SubagentGroup(group, live = true)
        assertEquals(listOf("bugs", "speed"), card.agents.map { it.title })
        assertEquals(listOf(Subagent.Status.Done, Subagent.Status.Queued), card.agents.map { it.status })
        assertEquals("review · 1 of 2 agents finished", card.title)
    }

    @Test
    fun `the agent working in the chat travels with the agents it starts`() {
        val fold = CanonicalTranscript()
        fold.apply(
            Json.parseToJsonElement(
                """{"reset":[
                {"id":"u","role":"user","createdAt":1,"parts":[{"id":"c","kind":"agentContext","agent":{"harness":"codex"}},{"id":"p","kind":"text","text":"go"}]},
                {"id":"e","role":"assistant","createdAt":2,"parts":[${tool("a", "Agent: Look", "running")}]}]}"""
            )
        )
        val group = TranscriptGroup.project(fold.messages("c")).last()
        assertEquals("codex", SubagentGroup(group, live = true).agents.single().provider)
        assertEquals("Thinking…", Subagent.doing(emptyList()))
    }
}
