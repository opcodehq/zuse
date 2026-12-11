package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.yield

class AIConsentGateTests {
    @Test
    fun `allowed sends never ask`() = runTest {
        var asked = 0
        val gate = AIConsentGate(true, {}) { asked++; false }
        assertTrue(gate.request())
        gate.require()
        assertTrue(gate.allowsFlush(retry = false, queued = true))
        assertEquals(0, asked)
    }

    @Test
    fun `allowing persists and two sends share one question`() = runTest {
        val saved = mutableListOf<Boolean>()
        val answer = CompletableDeferred<Boolean>()
        var asked = 0
        val gate = AIConsentGate(false, { saved += it }) { asked++; answer.await() }
        val first = async { gate.request() }
        val second = async { gate.request() }
        yield()
        answer.complete(true)
        assertTrue(first.await())
        assertTrue(second.await())
        assertEquals(1, asked)
        assertEquals(listOf(true), saved)
        assertTrue(gate.allowed)
        assertFalse(gate.declined)
    }

    @Test
    fun `declining refuses and waiting messages stop asking until a retry`() = runTest {
        var asked = 0
        val gate = AIConsentGate(false, {}) { asked++; false }
        assertFalse(gate.allowsFlush(retry = false, queued = false))
        assertEquals(0, asked)
        assertFailsWith<ClientException> { gate.require() }
        assertTrue(gate.declined)
        assertFalse(gate.allowed)
        assertFalse(gate.allowsFlush(retry = false, queued = true))
        assertEquals(1, asked)
        assertFalse(gate.allowsFlush(retry = true, queued = true))
        assertEquals(2, asked)
    }
}
