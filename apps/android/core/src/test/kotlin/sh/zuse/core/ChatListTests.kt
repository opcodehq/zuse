package sh.zuse.core

import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.Locale
import kotlin.test.*
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*

class ChatListTests {
    private val zone = ZoneId.of("UTC")

    private fun at(text: String) = ZonedDateTime.parse(text).toInstant().toEpochMilli()

    private fun row(
        id: String,
        project: String?,
        activity: Long?,
        place: String = "device:laptop",
        status: ChatStatus = ChatStatus.Idle,
        preview: String? = null,
        branch: String? = null,
    ) =
        ChatRow(
            "$place|$id",
            id,
            place,
            if (place == "cloud") "Zuse Cloud" else "Laptop",
            project ?: CanonicalWorkspace.PROJECTLESS,
            project,
            "Chat $id",
            preview,
            status,
            branch,
            activity,
        )

    @Test
    fun `only a request that may have reached the host is uncertain`() {
        assertFalse(RequestOutcome.uncertain(RpcRequestFailure("Invalid", "Rejected by host")))
        assertFalse(RequestOutcome.uncertain(IllegalArgumentException("Choose a project.")))
        assertTrue(RequestOutcome.uncertain(ClientException("Connection lost. Reconnect to synchronize.")))
        assertTrue(RequestOutcome.uncertain(java.io.IOException("reset")))
    }

}
