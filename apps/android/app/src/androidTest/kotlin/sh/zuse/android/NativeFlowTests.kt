package sh.zuse.android

import android.content.Intent
import android.net.Uri
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import sh.zuse.core.*

@RunWith(AndroidJUnit4::class)
class NativeFlowTests {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private fun launch(uri: String) {
        compose.activityRule.scenario.onActivity { activity ->
            activity.startActivity(
                Intent(activity, MainActivity::class.java)
                    .setData(Uri.parse(uri))
                    .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
            )
        }
    }

    @Test
    fun encryptedLegacyArchiveMigratesWithoutRewritingHistoryDuringDraftEdits() =
        kotlinx.coroutines.runBlocking {
            val vault = (compose.activity.application as ZuseApplication).vault
            val identity = "migration-test:${java.util.UUID.randomUUID()}"
            val message =
                Message(
                    "m",
                    "s",
                    "assistant",
                    obj("_tag" to "assistant".json(), "text" to "Retained history".json()),
                )
            vault.write(
                "archive:$identity",
                obj(
                        "draft" to "Keep me".json(),
                        "messages" to WireJson.encodeToJsonElement(listOf(message)),
                    )
                    .toString(),
            )
            assertEquals(listOf(message), vault.archive(identity).messages)
            assertEquals("Keep me", vault.archive(identity).draft)
            val history = vault.read("history:$identity")
            vault.updateMetadata(identity) { it.copy(draft = "Edited") }
            assertEquals(history, vault.read("history:$identity"))
            assertEquals("Edited", vault.archive(identity).draft)
            assertEquals(
                JsonNull,
                WireJson.parseToJsonElement(vault.read("archive:$identity")!!).field("messages"),
            )
            val parameters = obj("projectId" to "project".json())
            val original =
                vault.prepareChatIntent("$identity:create", parameters, "Original prompt")
            val edited = vault.prepareChatIntent("$identity:create", parameters, "Edited prompt")
            assertEquals(original.first, edited.first)
            assertEquals("Original prompt", edited.second)
            assertEquals(JsonNull, edited.first.field("prompt"))
            vault.write("$identity:create", null)
            vault.write("history:$identity", null)
            vault.write("archive:$identity", null)
        }

}
