package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.runBlocking
import okhttp3.*
import okhttp3.mockwebserver.*
import okhttp3.tls.HandshakeCertificates
import okhttp3.tls.HeldCertificate

class CloudClientTests {
    @Test
    fun `local account HTTP requires explicit opt in and stays on its origin`() = runBlocking {
        val server = MockWebServer()
        server.start()
        try {
            val origin = "http://127.0.0.1:${server.port}"
            var credentials = 0
            val token: suspend () -> String = { credentials++; "test-account" }
            assertFailsWith<IllegalArgumentException> { CloudClient(origin, token).request("/v1/environments") }
            assertEquals(0, credentials)
            val local = CloudClient(origin, token, allowLoopbackHttp = true)
            server.enqueue(MockResponse().setBody("{\"environments\":[]}"))
            assertTrue(local.environments().isEmpty())
            assertEquals("Bearer test-account", server.takeRequest().getHeader("Authorization"))
            for (target in listOf("http://example.test", "http://localhost:${server.port}", "http://192.168.1.2")) {
                assertFailsWith<IllegalArgumentException> { CloudClient(target, token, allowLoopbackHttp = true).request("/") }
            }
            assertFailsWith<IllegalArgumentException> { local.request("http://example.test/steal") }
            assertEquals(1, credentials)
        } finally { server.shutdown() }
    }
    @Test
    fun `an organization scope goes on cloud routes only`(): Unit = runBlocking {
        val server = MockWebServer()
        server.dispatcher =
            object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest) =
                    MockResponse().setBody("{\"workspaces\":[],\"environments\":[],\"projects\":[]}")
            }
        server.start()
        try {
            val origin = "http://127.0.0.1:${server.port}"
            val team = CloudClient(origin, { "account" }, allowLoopbackHttp = true, organizationId = "org_team")
            team.chats()
            team.request("/v1/cloud/projects")
            team.environments()
            val scopes = List(3) { server.takeRequest().let { it.path to it.getHeader("x-zuse-workspace") } }
            assertEquals("organization:org_team", scopes.single { it.first == "/v1/cloud/workspaces" }.second)
            assertEquals("organization:org_team", scopes.single { it.first == "/v1/cloud/projects" }.second)
            // Personal computers refuse an organization scope.
            assertNull(scopes.single { it.first == "/v1/environments" }.second)
            CloudClient(origin, { "account" }, allowLoopbackHttp = true, organizationId = "").chats()
            assertNull(server.takeRequest().getHeader("x-zuse-workspace"))
            CloudClient(origin, { "account" }, allowLoopbackHttp = true).chats()
            assertNull(server.takeRequest().getHeader("x-zuse-workspace"))
        } finally { server.shutdown() }
    }
    @Test
    fun `removing a computer from the account names it and surfaces refusals`(): Unit = runBlocking {
        val server = MockWebServer()
        server.enqueue(MockResponse().setBody("{\"ok\":true}"))
        server.enqueue(MockResponse().setResponseCode(503).setBody("{\"error\":\"managed_tunnel_disabled\"}"))
        server.start()
        try {
            val cloud =
                CloudClient(
                    "http://127.0.0.1:${server.port}", { "account" }, allowLoopbackHttp = true, organizationId = "org_team",
                )
            cloud.unlinkEnvironment("studio")
            val request = server.takeRequest()
            assertEquals("POST", request.method)
            assertEquals("/v1/client/environment-unlink", request.path)
            assertEquals("{\"environmentId\":\"studio\"}", request.body.readUtf8())
            // Personal computers refuse an organization scope.
            assertNull(request.getHeader("x-zuse-workspace"))
            assertFailsWith<HttpRequestFailure> { cloud.unlinkEnvironment("studio") }
        } finally { server.shutdown() }
    }
    @Test
    fun `deleting the account sends an empty DELETE and surfaces refusals`(): Unit = runBlocking {
        val server = MockWebServer()
        server.enqueue(MockResponse().setResponseCode(202).setBody("{\"cleanupPending\":true}"))
        server.enqueue(MockResponse().setResponseCode(500))
        server.start()
        try {
            val cloud =
                CloudClient("http://127.0.0.1:${server.port}", { "account" }, allowLoopbackHttp = true)
            cloud.deleteAccount()
            val request = server.takeRequest()
            assertEquals("DELETE", request.method)
            assertEquals("/v1/account", request.path)
            assertEquals(0L, request.bodySize)
            assertEquals("Bearer account", request.getHeader("Authorization"))
            assertFailsWith<HttpRequestFailure> { cloud.deleteAccount() }
        } finally { server.shutdown() }
    }
    @Test
    fun `cloud requests keep bearer tokens on the configured secure origin and reject redirects`() =
        runBlocking {
            val certificate =
                HeldCertificate.Builder().addSubjectAlternativeName("localhost").build()
            val serverTls = HandshakeCertificates.Builder().heldCertificate(certificate).build()
            val trusted =
                HandshakeCertificates.Builder()
                    .addTrustedCertificate(certificate.certificate)
                    .build()
            val server = MockWebServer()
            server.useHttps(serverTls.sslSocketFactory(), false)
            server.enqueue(MockResponse().setBody("{\"workspaces\":[]}"))
            server.enqueue(
                MockResponse()
                    .setResponseCode(302)
                    .setHeader("Location", "https://other.example/leak")
            )
            server.start()
            try {
                val http =
                    RpcClient.defaultHttp()
                        .newBuilder()
                        .sslSocketFactory(trusted.sslSocketFactory(), trusted.trustManager)
                        .build()
                val cloud = CloudClient(server.url("/").toString(), { "account-secret" }, http)
                assertEquals(emptyList(), cloud.chats())
                val request = server.takeRequest()
                assertEquals("/v1/cloud/workspaces", request.path)
                assertEquals("Bearer account-secret", request.getHeader("Authorization"))
                assertFails { cloud.request("/redirect") }
                assertFails { cloud.request("https://other.example/leak") }
                assertEquals(2, server.requestCount)
            } finally {
                server.shutdown()
            }
        }
}
