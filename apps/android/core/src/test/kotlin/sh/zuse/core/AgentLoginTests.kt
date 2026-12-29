package sh.zuse.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject

class AgentLoginTests {
    private fun json(text: String): JsonElement = WireJson.parseToJsonElement(text)

    private fun login(id: String, agent: String = "claude-code", active: Boolean = false, cloud: Boolean = false) =
        AgentLogin(id, agent, id, active, cloud)

    @Test
    fun aComputersAccountsAreNamedApart() {
        val listed =
            json(
                """{"accounts":[
                {"id":"a","harness":"claude-code","email":"sam@example.com","active":true,"switchable":true},
                {"id":"b","harness":"claude-code","email":"sam@work.example","active":false,"switchable":true},
                {"id":"c","harness":"codex","email":"sam@example.com","displayName":" Sam ","active":true,"switchable":true},
                {"id":"d","harness":"codex","email":"kim@example.com","active":false,"switchable":true},
                {"id":"e","harness":"codex","email":"locked@example.com","active":false,"switchable":false},
                {"id":"f","harness":"opencode","email":"sam@example.com","active":true,"switchable":true}
                ],"warnings":[]}"""
            )
        val logins = AgentLogin.saved(listed, JsonNull)
        assertEquals(listOf("a", "b", "c", "d"), logins.map { it.id })
        // Two of the same short name show their whole address.
        assertEquals(listOf("sam@example.com", "sam@work.example", "Sam", "kim"), logins.map { it.name })
        assertEquals(listOf("a", "c"), logins.filter { it.active }.map { it.id })
        // The names given in Settings win.
        val named = AgentLogin.saved(listed, json("""{"claude-code/b":"Work"}"""))
        assertEquals(listOf("sam@example.com", "Work", "Sam", "kim"), named.map { it.name })
        assertEquals("W", named[1].initials)
        assertEquals(emptyList(), AgentLogin.saved(JsonNull, JsonNull))
    }

    @Test
    fun anAccountIsOnlyChosenWhereThereAreSeveral() {
        val logins = listOf(login("a", active = true), login("b"), login("c", "codex", active = true))
        fun choices(agent: String, model: String = "m", picked: String? = null) =
            AgentLogin.choices(logins, agent, model, picked).map { it.id }
        assertEquals(listOf("a", "b"), choices("claude-code"))
        assertEquals(emptyList(), choices("codex"))
        assertEquals(emptyList(), choices("opencode"))
        // The one picked is gone: the one that is left can be picked instead.
        assertEquals(listOf("c"), choices("codex", picked = "x"))
        // Another agent's pick says nothing about this one.
        assertEquals(emptyList(), choices("codex", picked = "b"))
        // On a computer Zuse's own agent has its own logins; in the cloud a connected plan pays.
        assertEquals(emptyList(), choices("zuse", "chatgpt/gpt-5.5"))
        val cloud = listOf(login("c1", "codex", cloud = true), login("c2", "codex", cloud = true))
        fun paid(model: String) = AgentLogin.choices(cloud, "zuse", model).size
        assertEquals(2, paid("chatgpt/gpt-5.5"))
        assertEquals(0, paid("supergrok/grok-5"))
        assertEquals(0, paid("managed/glm-5"))
    }

    @Test
    fun theAccountInUseIsThePickedOneElseTheActiveOne() {
        val logins = listOf(login("a"), login("b", active = true), login("c", "codex", active = true))
        fun current(picked: String?) = AgentLogin.current(picked, logins.take(2), logins)?.id
        assertEquals("b", current(null))
        assertEquals("a", current("a"))
        // Picked for the agent used before.
        assertEquals("b", current("c"))
        // Gone: nothing stands in for it unseen.
        assertNull(current("x"))
    }

    @Test
    fun aConfigKeepsItsOtherOptionsWhenItsAccountChanges() {
        val moved = json("""{"harness":"codex","model":"m","modelOptions":{"fast":"on"}}""").settingAccount("a")
        assertEquals("a", moved.account)
        assertEquals("on", moved.field("modelOptions").text("fast"))
        assertEquals("a", json("""{"harness":"codex","modelOptions":null}""").settingAccount("a").account)
        // The same agent's other models stay on the account; another agent starts without one.
        assertEquals("a", CanonicalWorkspace.config(moved, "codex", "n").account)
        assertNull(CanonicalWorkspace.config(moved, "claude-code", "n").account)
        assertEquals("a", CanonicalWorkspace.session(obj("id" to "c".json(), "config" to moved)).account)
    }

    @Test
    fun aCloudChatsAccountIsPickedForTheAgentItSignsIn() {
        val saved =
            json("""{"harness":"codex","model":"gpt-5.5","modelOptions":{"zuseAgentAccount":"c1","fast":"on"}}""") as JsonObject
        var choices = CloudChatChoices().pick("c2", "codex", "c", saved)
        val next = choices.applied(saved, "c")
        assertEquals("c2", next.account)
        assertEquals("on", next.field("modelOptions").text("fast"))
        assertEquals(saved, choices.applied(saved, "d"))
        // Another of its models runs on it too, without options it may not have.
        choices = choices.pick(CloudChatChoices.Field.Model, "gpt-5.5-mini", "c", "gpt-5.5")
        assertEquals(obj(AgentLogin.OPTION to "c2".json()), choices.applied(saved, "c").field("modelOptions"))
        // Another agent doesn't.
        choices =
            choices.pick(CloudChatChoices.Field.Harness, "claude-code", "c", "codex")
                .pick(CloudChatChoices.Field.Model, "opus", "c", "gpt-5.5")
        assertNull(choices.applied(saved, "c").account)
        choices = choices.pick("a2", "claude-code", "c", saved)
        assertEquals("a2", choices.applied(saved, "c").account)
        // A message sent before the chat's settings are known carries the same.
        assertEquals(choices.applied(saved, "c"), CloudChatChoices.with(assertNotNull(choices.picked("c")), saved))
        // The message took it there.
        val now = json("""{"harness":"claude-code","model":"opus","modelOptions":{"zuseAgentAccount":"a2"}}""")
        choices = choices.settle("c", now)
        assertNull(choices.account("c"))
        assertEquals(now, choices.applied(now, "c"))
    }

    @Test
    fun aCloudAccountPickEndsWhenAnotherIsPickedElsewhere() {
        val saved = json("""{"harness":"codex","model":"m","modelOptions":{}}""")
        // Picked before the chat's settings were known.
        var choices = CloudChatChoices().pick("c2", "codex", "c", null).settle("c", saved.settingAccount("c1"))
        assertEquals("c2", choices.applied(saved.settingAccount("c1"), "c").account)
        // A computer's own list doesn't say the account, which ends nothing.
        choices = choices.settle("c", saved)
        assertEquals("c2", choices.applied(saved, "c").account)
        choices = choices.inherit("c", "side")
        assertEquals("c2", choices.account("side"))
        choices = choices.settle("c", saved.settingAccount("c3"))
        assertEquals("c3", choices.applied(saved.settingAccount("c3"), "c").account)
        // Picking the chat's own again is no pick.
        assertNull(choices.pick("c3", "codex", "c", saved.settingAccount("c3")).picked("c"))
        // What an earlier version kept still loads.
        assertNull(WireJson.decodeFromString<CloudChatChoices>("""{"picks":{}}""").account("c"))
    }

    @Test
    fun theServersAccountIsOneOfAChatsSettings() {
        val view = CloudSettings.parse(json("""{"settings":{"harness":"codex","model":"m"},"account":"connection_1","revision":4}"""))
        assertEquals("connection_1", view?.settings?.account)
        assertNull(CloudSettings.parse(json("""{"account":"connection_1","revision":4}"""))?.settings)
    }

    @Test
    fun aCloudChatsAccountsAreTheOnesThatPay() {
        val logins =
            json(
                    """{"offers":{"offers":[
                    {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c1","label":"API key"},"models":[{"id":"opus","label":"Opus"}]},
                    {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connection","connectionId":"c2","label":"API key"},"models":[{"id":"opus","label":"Opus"}]},
                    {"agent":"claude-code","name":"Claude Code","payer":{"kind":"connectRequired"},"models":[{"id":"opus","label":"Opus"}]},
                    {"agent":"codex","name":"Codex","payer":{"kind":"connection","connectionId":"c3","owner":"workspace"},"models":[{"id":"gpt","label":"GPT"}]},
                    {"agent":"zuse","name":"Zuse","payer":{"kind":"credits"},"models":[{"id":"managed/glm","label":"GLM"}]}
                    ]}}"""
                )
                .decode<CloudChatModels>()
                .logins()
        assertEquals(listOf("c1", "c2", "c3"), logins.map { it.id })
        assertEquals(listOf("API key", "API key 2", "Workspace"), logins.map { it.name })
        assertEquals(listOf(true, false, true), logins.map { it.active })
    }

    @Test
    fun newChatsRememberAnAccountForEachPlace() {
        val choices = NewChatChoices().pick(login("a", "codex"), "mac").pick(login("b", "codex"), "cloud")
        val kept = WireJson.decodeFromString<NewChatChoices>(WireJson.encodeToString(choices))
        assertEquals("a", kept.account("codex", "mac"))
        assertEquals("b", kept.account("codex", "cloud"))
        assertNull(kept.account("claude-code", "mac"))
    }
}
