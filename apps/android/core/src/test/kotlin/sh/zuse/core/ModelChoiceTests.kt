package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class ModelChoiceTests {
    private fun config(sandbox: String, model: String = "sonnet"): JsonElement =
        obj("harness" to "claude-code".json(), "model" to model.json(), "sandbox" to sandbox.json())

    private fun catalog(): List<ModelProvider> =
        ModelProvider.parse(
            WireJson.parseToJsonElement(
                """
                {"providers":{
                  "claude-code":{"displayName":"Claude","defaultModelId":"sonnet","models":[
                    {"id":"sonnet","label":"Sonnet"},
                    {"id":"opus","label":"Opus","optionDescriptors":[{"id":"reasoning","kind":"select",
                      "options":[{"id":"low","label":"Low"},{"id":"high","label":"High"}]}]}]},
                  "codex":{"displayName":"Codex","models":[{"id":"sol","label":"Sol"},
                    {"id":"gone","label":"Gone","available":false}]},
                  "empty":{"models":[]}}}
                """
            )
        )

    @Test
    fun `a catalog lists agents with models they can run`() {
        val catalog = catalog()
        assertEquals(listOf("claude-code", "codex"), catalog.map { it.id })
        assertEquals("Claude", catalog[0].name)
        assertEquals(listOf("sol"), catalog[1].models.map { it.id })
        assertEquals("high", catalog[0].models[1].reasoning?.options?.last()?.id)
        assertNull(catalog[0].models[0].reasoning)
    }

    @Test
    fun `a cloud pick is carried by the next message`() {
        var choices = CloudChatChoices()
        choices = choices.pick(CloudChatChoices.Field.Sandbox, AccessLevel.FULL, "c", AccessLevel.ASK)
        choices = choices.pick(CloudChatChoices.Field.Model, "opus", "c", "sonnet")
        val next = choices.applied(config(AccessLevel.ASK), "c")
        assertEquals(AccessLevel.FULL, next.text("sandbox"))
        assertEquals("opus", next.text("model"))
        assertEquals("claude-code", next.text("harness"))
        // Other chats keep their own.
        assertEquals(config(AccessLevel.ASK), choices.applied(config(AccessLevel.ASK), "d"))
        // Picking the saved setting again takes the pick back.
        choices = choices.pick(CloudChatChoices.Field.Sandbox, AccessLevel.ASK, "c", AccessLevel.ASK)
        assertEquals(AccessLevel.ASK, choices.applied(config(AccessLevel.ASK), "c").text("sandbox"))
    }

    @Test
    fun `a cloud pick ends when the chat's own setting changes`() {
        var choices = CloudChatChoices()
        choices = choices.pick(CloudChatChoices.Field.Sandbox, AccessLevel.FULL, "c", AccessLevel.ASK)
        choices = choices.pick(CloudChatChoices.Field.Model, "opus", "c", "sonnet")
        choices = choices.settle("c", config(AccessLevel.FULL))
        assertEquals(AccessLevel.FULL, choices.applied(config(AccessLevel.FULL), "c").text("sandbox"))
        assertEquals("opus", choices.value(CloudChatChoices.Field.Model, "c", "sonnet"))
        // Set back on another device, it stays back.
        assertEquals(AccessLevel.ASK, choices.value(CloudChatChoices.Field.Sandbox, "c", AccessLevel.ASK))
        // A chat whose saved sandbox is missing from its config no longer has the one picked over.
        val settled =
            CloudChatChoices()
                .pick(CloudChatChoices.Field.Sandbox, AccessLevel.FULL, "c", AccessLevel.ASK)
                .settle("c", obj("harness" to "claude-code".json(), "model" to "sonnet".json()))
        assertEquals(AccessLevel.ASK, settled.value(CloudChatChoices.Field.Sandbox, "c", AccessLevel.ASK))
    }

    @Test
    fun `a pick made before the chat's settings are known stands over what they turn out to be`() {
        val model = CloudChatChoices.Field.Model
        val picked = CloudChatChoices().pick(CloudChatChoices.Field.Harness, "claude-code", "c", null).pick(model, "opus", "c", null)
        assertEquals("opus", picked.applied(config(AccessLevel.ASK), "c").text("model"))
        val settled = picked.settle("c", config(AccessLevel.ASK))
        assertEquals("opus", settled.applied(config(AccessLevel.ASK), "c").text("model"))
        // From then on it ends like any other: when the chat's own model changes.
        assertEquals("haiku", settled.value(model, "c", "haiku"))
        // What the chat had already is no pick.
        assertNull(CloudChatChoices().pick(model, "sonnet", "c", null).settle("c", config(AccessLevel.ASK)).picked("c"))
    }

    @Test
    fun `an added cloud session starts with its chat's picks`() {
        val choices =
            CloudChatChoices()
                .pick(CloudChatChoices.Field.Model, "opus", "c", "sonnet")
                .inherit("c", "added")
                .inherit("unpicked", "other")
        assertEquals("opus", choices.applied(config(AccessLevel.ASK), "added").text("model"))
        assertEquals(config(AccessLevel.ASK), choices.applied(config(AccessLevel.ASK), "other"))
    }

    @Test
    fun `a cloud chat can move to another agent`() {
        val saved =
            config(AccessLevel.ASK)
                .setting("reasoning", "high".json())
                .setting("modelOptions", obj("speed" to "fast".json()))
        var choices =
            CloudChatChoices()
                .pick(CloudChatChoices.Field.Harness, "codex", "c", "claude-code")
                .pick(CloudChatChoices.Field.Model, "gpt", "c", "sonnet")
        val next = choices.applied(saved, "c")
        assertEquals("codex", next.text("harness"))
        assertEquals("gpt", next.text("model"))
        assertEquals(JsonNull, next.field("reasoning"))
        assertEquals(obj(), next.field("modelOptions"))
        assertEquals(AccessLevel.ASK, next.text("sandbox"))
        // Changed elsewhere, neither stands.
        val moved = saved.setting("harness", "grok".json())
        assertEquals(moved, choices.applied(moved, "c"))
        choices = choices.settle("c", moved)
        assertEquals(CloudChatChoices(), choices)
        // Saved between launches.
        val kept = CloudChatChoices().pick(CloudChatChoices.Field.Model, "opus", "c", "sonnet")
        assertEquals(kept, WireJson.decodeFromString<CloudChatChoices>(WireJson.encodeToString(kept)))
    }

    @Test
    fun `a chat's config keeps its settings only for the same agent`() {
        val saved = config(AccessLevel.FULL).setting("reasoning", "high".json())
        assertEquals(
            saved.setting("model", "opus".json()),
            CanonicalWorkspace.config(saved, "claude-code", "opus"),
        )
        val agent = CanonicalWorkspace.config(saved, "codex", "gpt")
        assertEquals("codex", agent.text("harness"))
        assertEquals(JsonNull, agent.field("reasoning"))
        assertEquals(AccessLevel.FULL, agent.text("sandbox"))
    }

    @Test
    fun `new chats start with the last agent model and reasoning`() {
        val catalog = catalog()
        var choices = NewChatChoices()
        val first = assertNotNull(choices.agent(catalog))
        assertEquals("claude-code", first.id)
        assertEquals("sonnet", choices.model(first))
        choices =
            choices
                .pick("claude-code", "opus")
                .pick(mapOf("reasoning" to "high"), "claude-code", "opus")
                .pick("codex", "sol")
        val saved = WireJson.decodeFromString<NewChatChoices>(WireJson.encodeToString(choices))
        assertEquals(choices, saved)
        assertEquals("codex", saved.agent(catalog)?.id)
        assertEquals("opus", saved.model(catalog[0]))
        assertEquals(mapOf("reasoning" to "high"), saved.options(catalog[0], "opus"))
        assertTrue(saved.options(catalog[0], "sonnet").isEmpty())
        assertEquals("claude-code", saved.agent(catalog) { it == "claude-code" }?.id)
        assertNull(saved.agent(emptyList()))
    }

    @Test
    fun `choices no longer offered are dropped`() {
        val catalog = catalog()
        val choices =
            NewChatChoices()
                .pick("claude-code", "retired")
                .pick(mapOf("reasoning" to "max", "other" to "low"), "claude-code", "opus")
        assertEquals("sonnet", choices.model(catalog[0]))
        assertTrue(choices.options(catalog[0], "opus").isEmpty())
        val other = WireJson.decodeFromString<NewChatChoices>("""{"cloud":true,"later":1}""")
        assertTrue(other.cloud)
        assertNull(other.access)
        assertEquals("claude-code", other.agent(catalog)?.id)
    }

    @Test
    fun `the same repository is picked on every computer`() {
        val laptop = listOf("a" to "github.com/acme/zuse", "b" to "github.com/Other/zuse", "notes" to null)
        val desktop = listOf("x" to "github.com/acme/site", "y" to "https://github.com/other/zuse.git")
        var choices = NewChatChoices()
        assertNull(choices.project(laptop, "laptop"))
        choices = choices.pick("b", "github.com/Other/zuse", "laptop")
        assertEquals("y", choices.project(desktop, "desktop"))
        assertEquals("other/zuse", choices.repositoryName)
        choices = choices.pick("x", "github.com/acme/site", "desktop")
        assertEquals("b", choices.project(laptop, "laptop"))
        choices = choices.pick("notes", null, "laptop")
        assertEquals("x", choices.project(desktop, "desktop"))
        assertEquals("notes", choices.project(laptop, "laptop"))
    }

    @Test
    fun `repositories of one name show their owners`() {
        assertEquals(
            listOf("swarajbachu/zuse", "opcodehq/zuse", "notes", "acme/web (web)", "acme/web (web-2)", "acme/api (/work/api)", "acme/api (/old/api)"),
            RepositoryNames.labels(
                listOf(
                    RepositoryNames.Entry("zuse", "github.com/swarajbachu/zuse"),
                    RepositoryNames.Entry("zuse", "https://github.com/opcodehq/zuse.git"),
                    RepositoryNames.Entry("notes", null),
                    RepositoryNames.Entry("web", "github.com/acme/web"),
                    RepositoryNames.Entry("web-2", "github.com/acme/web"),
                    RepositoryNames.Entry("api", "github.com/acme/api", "/work/api"),
                    RepositoryNames.Entry("api", "github.com/acme/api", "/old/api"),
                )
            ),
        )
    }

    @Test
    fun `agents are named as the transcript names them`() {
        assertEquals("Sonnet 4.5", AgentLabel.label(obj("harness" to "claude-code".json(), "model" to "claude-sonnet-4-5-20250929".json())))
        assertEquals("GPT-5 Codex", AgentLabel.label(obj("harness" to "codex".json(), "model" to "gpt-5-codex".json())))
        assertEquals("Claude Code", AgentLabel.label(obj("harness" to "claude-code".json())))
    }

    @Test
    fun `a change of agent shows in the transcript`() {
        fun context(id: String, previous: JsonElement?) =
            obj(
                "id" to id.json(),
                "role" to "assistant".json(),
                "parts" to
                    JsonArray(
                        listOf(
                            obj(
                                "id" to "a".json(),
                                "kind" to "agentContext".json(),
                                "agent" to obj("harness" to "codex".json(), "model" to "gpt-5".json()),
                                "previousAgent" to previous,
                            )
                        )
                    ),
            )
        val fold = CanonicalTranscript()
        fold.apply(
            obj(
                "reset" to
                    JsonArray(
                        listOf(
                            context("first", null),
                            context("moved", obj("harness" to "claude-code".json(), "model" to "claude-opus-4-1".json())),
                        )
                    )
            )
        )
        val rows = fold.messages("chat")
        assertEquals(listOf("moved:a"), rows.map { it.id })
        assertEquals("agentContext", rows.single().kind)
    }
}
