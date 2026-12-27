package sh.zuse.core

import kotlin.test.Test
import kotlin.test.assertEquals

class SavedComputersTests {
    private fun paired(id: String, address: String, computer: String?, tunnel: Boolean = false) =
        SavedDevice(id, "Computer", address, "", environmentId = computer, tunnel = tunnel)

    private fun listed(key: String, name: String, endpoint: String? = null, connected: Boolean = false) =
        ListedComputer(key, name, endpoint, connected)

    @Test
    fun `pairing again replaces every older entry of that computer`() {
        val next = paired("new", "ws://10.0.0.5:27657/api/paired-rpc/new", "studio")
        val replaced =
            SavedComputers.replacedBy(
                next,
                listOf(
                    paired("moved", "ws://10.0.0.9:27657/a", "studio"),
                    // Never got to say who it is, at the same address.
                    paired("failed", "ws://10.0.0.5:27657/b", null),
                    paired("port", "ws://10.0.0.5:9000/c", null),
                    // Another computer that had this address before.
                    paired("other", "ws://10.0.0.5:27657/d", "laptop"),
                ),
            )
        assertEquals(listOf("moved", "failed"), replaced.map { it.id })
    }

    @Test
    fun `computers behind their own tunnels don't share this phone's end`() {
        val one = paired("one", "ws://127.0.0.1:27657/a", null, tunnel = true)
        val two = paired("two", "ws://127.0.0.1:27657/b", "studio", tunnel = true)
        assertEquals(emptyList(), SavedComputers.replacedBy(two, listOf(one)))
    }

    @Test
    fun `a computer on the account and paired is listed once`() {
        val account = listOf("studio", "laptop").map { RemoteEnvironment(it, providerKind = "desktop") }
        val paired = listOf(paired("a", "ws://a:1", "studio"), paired("b", "ws://b:1", null))
        assertEquals(listOf("laptop"), SavedComputers.unpaired(account, paired).map { it.environmentId })
    }

    @Test
    fun `only an offline twin of a connected computer looks outdated`() {
        assertEquals(
            mapOf("old" to "new", "moved" to "new"),
            SavedComputers.outdated(
                listOf(
                    listed("old", "Studio.local"),
                    listed("new", "studio", "10.0.0.5:1", connected = true),
                    listed("moved", "Renamed", "10.0.0.5:1"),
                    listed("laptop", "Laptop", "10.0.0.6:1"),
                )
            ),
        )
        // Both off: neither is known to be the current one. Both on: they are two computers.
        assertEquals(emptyMap(), SavedComputers.outdated(listOf(listed("a", "Studio"), listed("b", "Studio"))))
        assertEquals(
            emptyMap(),
            SavedComputers.outdated(listOf(listed("a", "Studio", connected = true), listed("b", "Studio", connected = true))),
        )
        // Computers without a name have nothing in common.
        assertEquals(
            emptyMap(),
            SavedComputers.outdated(listOf(listed("a", "Computer"), listed("b", "Computer", connected = true))),
        )
    }
}
