package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.runBlocking

/** The order of one try at sending a message to a computer this device reaches itself. */
class PendingDeliveryTests {
    private val events = ArrayList<String>()
    /** The computer's connection, which can go away at any moment. */
    private var connected = true

    private suspend fun attempt(
        prepare: suspend (String) -> String = { events += "prepared"; "command" },
        open: () -> Boolean = { true },
        send: suspend (String, String) -> Unit = { via, _ -> events += "sent over $via" },
    ) =
        PendingDelivery.attempt(
            connection = { events += "read"; "rpc".takeIf { connected } },
            prepare = prepare,
            open = open,
            markAttempted = { events += "attempted" },
            send = send,
        )

    @Test
    fun `without a connection a message is never called attempted`() = runBlocking {
        connected = false
        assertEquals(PendingDelivery.NotSent, attempt())
        assertEquals(listOf("read"), events)
    }

    @Test
    fun `a connection that drops while attempted is saved was read before, so the message is tried over it`() = runBlocking {
        val outcome =
            PendingDelivery.attempt(
                connection = { events += "read"; "rpc".takeIf { connected } },
                prepare = { events += "prepared"; "command" },
                open = { true },
                // The computer goes away during the save.
                markAttempted = { events += "attempted"; connected = false },
                send = { via: String, _: String -> events += "sent over $via" },
            )
        assertEquals(PendingDelivery.Sent, outcome)
        assertEquals(listOf("read", "prepared", "attempted", "sent over rpc"), events)
    }

    @Test
    fun `what refuses before the message leaves does so before it is called attempted`() = runBlocking {
        val refused = attempt(prepare = { throw IllegalArgumentException("Upload this attachment to the connected host again.") })
        assertEquals(false, (refused as PendingDelivery.Refused).attempted)
        assertEquals(listOf("read"), events)
        events.clear()
        // The chat was left meanwhile: nothing is changed.
        assertEquals(PendingDelivery.NotSent, attempt(open = { false }))
        assertEquals(listOf("read", "prepared"), events)
    }

    @Test
    fun `a refusal of the send itself is certain, anything unclear is thrown with the message attempted`() = runBlocking {
        val refused = attempt(send = { _, _ -> throw IllegalArgumentException("Not allowed") })
        assertEquals(true, (refused as PendingDelivery.Refused).attempted)
        events.clear()
        assertFailsWith<java.io.IOException> { attempt(send = { _, _ -> throw java.io.IOException("reset") }) }
        assertEquals(listOf("read", "prepared", "attempted"), events)
    }
}
