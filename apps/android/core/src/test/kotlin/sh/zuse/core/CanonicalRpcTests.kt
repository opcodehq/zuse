package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.first
import kotlinx.serialization.json.*
import okhttp3.*
import okhttp3.mockwebserver.*

class CanonicalRpcTests {
    /** A cloud gateway that refuses any Origin, says it is available and answers every call. */
    private fun gateway(): MockWebServer {
        val server = MockWebServer()
        server.dispatcher =
            object : okhttp3.mockwebserver.Dispatcher() {
                override fun dispatch(request: RecordedRequest): MockResponse =
                    if (request.getHeader("Origin") != null) MockResponse().setResponseCode(403)
                    else
                        MockResponse()
                            .setHeader("Sec-WebSocket-Protocol", CloudGateway.RUST)
                            .withWebSocketUpgrade(
                                object : WebSocketListener() {
                                    override fun onOpen(webSocket: WebSocket, response: Response) {
                                        webSocket.send("""{"_zuseGateway":"availability","state":"available"}""")
                                    }

                                    override fun onMessage(webSocket: WebSocket, text: String) {
                                        val id = WireJson.parseToJsonElement(text).jsonObject.getValue("id")
                                        webSocket.send(obj("id" to id, "ok" to obj()).toString())
                                    }
                                }
                            )
            }
        server.start()
        return server
    }

    private fun MockWebServer.client(expiresAt: Long? = null) =
        RpcClient(
            url("/v1/cloud/workspaces/w/gateway").toString().replace("http:", "ws:"),
            listOf(CloudGateway.RUST, "ticket"),
            cloudExpiresAt = expiresAt,
        )

    /** The ticket only opens the connection; the gateway itself ends one whose access has ended. */
    @Test
    fun `a cloud chat's connection stays open after its ticket expires`() = runBlocking {
        val server = gateway()
        val expiry = System.currentTimeMillis() + 1_500
        val client = server.client(expiry)
        try {
            client.connect()
            delay(expiry - System.currentTimeMillis() + 500)
            assertEquals(obj(), client.call("EngineInfo"))
        } finally {
            client.close()
            server.shutdown()
        }
    }

    @Test
    fun `an expired ticket opens nothing`() = runBlocking {
        val server = gateway()
        val client = server.client(System.currentTimeMillis() - 1)
        try {
            assertFailsWith<IllegalStateException> { client.connect() }
            Unit
        } finally {
            client.close()
            server.shutdown()
        }
    }

    /** The cloud gateway answers 403 to an Origin it doesn't know, and the app is never one of those. */
    @Test
    fun `a cloud chat's connection sends no origin`() = runBlocking {
        val server = gateway()
        val client = server.client()
        try {
            client.connect()
            val upgrade = server.takeRequest()
            assertNull(upgrade.getHeader("Origin"))
            assertEquals("${CloudGateway.RUST}, ticket", upgrade.getHeader("Sec-WebSocket-Protocol"))
        } finally {
            client.close()
            server.shutdown()
        }
    }

    @Test
    fun `canonical connection authenticates without leaking token into URL and handles null streams errors`() =
        runBlocking {
            val requests = java.util.concurrent.LinkedBlockingQueue<JsonObject>()
            val cancelled = java.util.concurrent.CountDownLatch(1)
            val server = MockWebServer()
            server.enqueue(
                MockResponse()
                    .withWebSocketUpgrade(
                        object : WebSocketListener() {
                            override fun onMessage(socket: WebSocket, text: String) {
                                val frame = WireJson.parseToJsonElement(text).jsonObject
                                requests.add(frame)
                                if (frame.flag("cancel")) cancelled.countDown()
                                val id = frame.getValue("id")
                                when (frame.text("method")) {
                                    "EngineInfo" ->
                                        socket.send(
                                            obj(
                                                    "id" to id,
                                                    "ok" to obj("deviceId" to "host".json()),
                                                )
                                                .toString()
                                        )
                                    "Null" ->
                                        socket.send(obj("id" to id, "ok" to JsonNull).toString())
                                    "WatchChats" ->
                                        socket.send(
                                            obj("id" to id, "item" to JsonArray(emptyList()))
                                                .toString()
                                        )
                                    "WatchSpaces" ->
                                        socket.send(
                                            obj(
                                                    "id" to id,
                                                    "item" to
                                                        JsonArray(
                                                            listOf(
                                                                obj(
                                                                    "id" to "project".json(),
                                                                    "path" to
                                                                        "/home/code/project".json(),
                                                                )
                                                            )
                                                        ),
                                                )
                                                .toString()
                                        )
                                    "ListHarnesses" ->
                                        socket.send(
                                            obj(
                                                    "id" to id,
                                                    "ok" to
                                                        JsonArray(
                                                            listOf(
                                                                obj(
                                                                    "id" to "codex".json(),
                                                                    "installed" to true.json(),
                                                                    "enabled" to true.json(),
                                                                )
                                                            )
                                                        ),
                                                )
                                                .toString()
                                        )
                                    "ListModels" ->
                                        socket.send(
                                            obj(
                                                    "id" to id,
                                                    "ok" to
                                                        JsonArray(
                                                            listOf(
                                                                obj(
                                                                    "id" to "model".json(),
                                                                    "label" to "Model".json(),
                                                                )
                                                            )
                                                        ),
                                                )
                                                .toString()
                                        )
                                    "Fail" ->
                                        socket.send(
                                            obj("id" to id, "err" to "denied".json()).toString()
                                        )
                                }
                            }
                        }
                    )
            )
            server.start()
            val client =
                RpcClient(
                    server.url("/api/rpc").toString().replace("http:", "ws:"),
                    token = "private-test-token",
                )
            try {
                client.connect()
                val upgrade = server.takeRequest()
                assertNull(upgrade.requestUrl!!.query)
                assertEquals("Bearer private-test-token", upgrade.getHeader("Authorization"))
                assertEquals(
                    server.url("/").toString().removeSuffix("/"),
                    upgrade.getHeader("Origin"),
                )
                val workspace = CanonicalWorkspace(client)
                assertEquals(Project("project", "project", path = "/home/code/project"), workspace.projects().first())
                assertEquals(CanonicalWorkspace.PROJECTLESS, workspace.projects().last().id)
                assertTrue(workspace.sessions("project").isEmpty())
                assertTrue(
                    workspace
                        .catalog()
                        .field("providers")
                        .field("codex")
                        .array("models")
                        .single()
                        .flag("available")
                )
                assertEquals(JsonNull, client.call("Null"))
                assertEquals(
                    JsonArray(emptyList()),
                    withTimeout(2000) { client.stream("WatchChats").first() },
                )
                assertFailsWith<RpcRequestFailure> { client.call("Fail") }
                assertTrue(cancelled.await(2, java.util.concurrent.TimeUnit.SECONDS))
                val frames = generateSequence { requests.poll() }.toList()
                assertTrue(frames.all { it["id"]!!.jsonPrimitive.longOrNull != null })
                assertTrue(frames.any { it.flag("cancel") })
            } finally {
                client.close()
                server.shutdown()
            }
        }
}
