package sh.zuse.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import sh.zuse.core.ProgressState.*
import sh.zuse.core.ProgressStep.Place
import sh.zuse.core.ProgressUpdate.Shown

class ProgressTests {
    private val now = 1_800_000_000_000L
    private val minute = 60_000L

    private fun chat(id: String, state: ProgressState, ago: Long = 0) = ProgressChat(id, state, now - ago)

    private fun update(vararg chats: ProgressChat) =
        ProgressUpdate(
            ProgressPicture(chats.toList(), chats.count { it.state == Working }, chats.count { it.state == Waiting }),
            now,
        )

    @Test
    fun workIsNotCalledRunningOnceTheNewsIsOld() {
        val running = update(chat("a", Working, 60 * minute))
        assertEquals(Shown.Chats(running.picture, null), running.shown(now))
        assertEquals(now + 10 * minute, running.nextChange(now))
        assertEquals(Shown.Chats(running.picture, now), running.shown(now + 10 * minute))
        assertEquals(Shown.Outdated, running.shown(now + 60 * minute))
        assertNull(running.nextChange(now + 60 * minute))
    }

    @Test
    fun resultsLeaveOnTheirOwn() {
        val ended = update(chat("a", Done, minute), chat("b", Failed, 5 * minute))
        assertEquals(now + 5 * minute, ended.nextChange(now))
        val left = ended.shown(now + 5 * minute) as Shown.Chats
        assertEquals(listOf("a"), left.picture.chats.map { it.id })
        assertEquals(Shown.Nothing, ended.shown(now + 9 * minute))
        assertEquals(Shown.Nothing, update().shown(now))
    }

    @Test
    fun theSummarySaysWhoNeedsYouFirst() {
        fun summary(waiting: Int, working: Int) = ProgressPicture(emptyList(), working, waiting).summary
        assertEquals("1 chat working", summary(0, 1))
        assertEquals("3 chats working", summary(0, 3))
        assertEquals("1 chat needs you", summary(1, 0))
        assertEquals("1 needs you, 2 working", summary(1, 2))
        assertEquals("2 need you, 1 working", summary(2, 1))
        assertEquals("Run finished", update(chat("a", Done)).picture.summary)
        assertEquals(4, ProgressPicture(listOf(chat("a", Waiting), chat("b", Done)), 4, 1).more)
    }

    @Test
    fun readsWhatTheServerSendsAndOpensItsTitles() {
        // The same bytes as in `zuse_protocol::phone_progress`.
        val key = ProgressKey.parse("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=")!!
        val sealed = "AAECAwQFBgcICQoLAWuuO7GNpzvhLvDi38kIDOSzCIWJ6ghaoawKdEUmCdv0Fg=="
        val closed = """"sealed":true,"title":"$sealed","steps":"$sealed""""
        fun row(id: String, more: String) = """{"id":"$id","state":"working","since":$now,"new":1,$more}"""
        val sent =
            """{"picture":{"chats":[${row("chat", closed)},${row("other", closed)},
            ${row("cloud", "\"title\":\"Release notes\"")},${row("broken", "\"sealed\":true,\"title\":\"?\"")}],
            "working":4,"waiting":0},"at":$now,"buzz":"chat"}"""
        val read = WireJson.decodeFromString<ProgressUpdate>(sent)
        assertEquals("chat", read.buzz)
        assertEquals(
            listOf("Fix the login page", "Chat", "Release notes", "Chat"),
            key.open(read.picture).chats.map { it.name },
        )
        assertEquals(listOf("Fix the login page", null), key.open(read.picture).chats.take(2).map { it.steps })
        assertEquals("Chat", read.picture.chats[0].name)
        assertEquals(List(4) { "Chat" }, key.open(read.picture.withoutNames()).chats.map { it.name })
        assertEquals("Chat", ProgressKey.create().open(read.picture).chats[0].name)
        assertNull(ProgressKey.parse("short"))
        assertEquals(key.encoded, ProgressKey.parse(key.encoded)?.encoded)
    }

    @Test
    fun aChatSaysHowFarItIsAndWhatItIsAt() {
        val run = ProgressRun(now, "codex", doing = "editing", steps = 7, done = 4, first = 2)
        fun going(state: ProgressState, run: ProgressRun?, steps: String? = null) =
            ProgressChat("a", state, now, "Login", run, steps)
        val going = going(Working, run, "Three\nFour\nFive\nSix")
        assertEquals(listOf(Place.Done, Place.Done, Place.Now, Place.Ahead), going.plan.map { it.place })
        assertEquals("Five", going.line)
        assertEquals("Login, 4 of 7 steps done, Five", going.spoken)
        assertEquals("Needs your answer", going(Waiting, run, "Three\nFour\nFive").line)
        // Without names, or without a plan, it still says what the agent does.
        assertEquals("Editing files", going(Working, run).line)
        val planless = going(Working, ProgressRun(now, "codex", doing = "painting"))
        assertEquals("Login, Working", planless.spoken)
        assertNull(planless.count)
    }
}
