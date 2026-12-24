package sh.zuse.android

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import sh.zuse.core.*

/** Signs a phone in from `files/seed.json`, which it deletes, and gives its chats their transcripts. */
@RunWith(AndroidJUnit4::class)
class SeedPhone {
    @Test
    fun seed(): Unit = runBlocking {
        assumeTrue(BuildConfig.DEPLOYMENT_PROFILE == "staging")
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as ZuseApplication
        val file = File(app.filesDir, "seed.json")
        val seed = WireJson.parseToJsonElement(file.readText())
        file.delete()
        app.vault.write("account", seed.field("account").toString())
        val account = Account(app.vault).apply { hydrate() }
        (seed.field("chats") as? JsonObject)?.forEach { (chat, rows) ->
            val (workspace, session) = chat.split("|")
            val messages =
                (rows as JsonArray).mapIndexed { index, row ->
                    val mine = row.text("role") == "user"
                    Message(
                        "$session-$index",
                        session,
                        if (mine) "user" else "assistant",
                        obj("_tag" to (if (mine) "text" else "assistant").json(), "text" to row.text("text")!!.json()),
                    )
                }
            app.vault.saveHistory("${account.identity}|workspace:$workspace|$session", messages)
        }
    }
}
