package sh.zuse.core

import kotlin.test.*

class ConnectionFailureTests {
    @Test
    fun failuresTheUserHasToFixStopTheRetries() {
        assertTrue(ConnectionFailure.needsUser(HttpRequestFailure(401, "Sign in again.", "authentication-required")))
        assertTrue(ConnectionFailure.needsUser(RpcRequestFailure("ConnectAuthError", "Not allowed.")))
        assertTrue(ConnectionFailure.needsUser(ClientException("The computer identity changed. Pair again.")))
    }

    @Test
    fun passingFailuresKeepRetrying() {
        assertFalse(ConnectionFailure.needsUser(HttpRequestFailure(503, "Busy.", "unavailable")))
        assertFalse(ConnectionFailure.needsUser(ClientException("Paired connection closed.")))
        assertFalse(ConnectionFailure.needsUser(java.io.IOException("Connection reset")))
    }
}
