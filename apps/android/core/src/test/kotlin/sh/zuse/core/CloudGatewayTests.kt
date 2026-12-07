package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.*
import okhttp3.*
import okhttp3.mockwebserver.*
import org.junit.Test

class CloudGatewayTests {
    @Test
    fun `ticket validation pins workspace protocol route generation and expiry`() {
        val ticket =
            obj(
                "workspaceId" to "workspace".json(),
                "wsUrl" to "wss://cloud.example/v1/cloud/workspaces/workspace/gateway".json(),
                "protocol" to CloudGateway.RUST.json(),
                "rpcProtocol" to CloudGateway.RPC.json(),
                "credential" to "private-ticket".json(),
                "generation" to 1.json(),
                "gatewayEpoch" to 1.json(),
                "expiresAt" to (System.currentTimeMillis() + 60_000).json(),
            )
        CloudGateway.validate(ticket, "workspace", CloudGateway.RUST)
        assertEquals(
            CloudGateway.RUST,
            CloudGateway.protocol(obj("rpcProtocol" to CloudGateway.RPC.json())),
        )
        for ((key, value) in
            listOf(
                "workspaceId" to "other".json(),
                "rpcProtocol" to CloudGateway.EFFECT.json(),
                "generation" to 0.json(),
                "gatewayEpoch" to 0.json(),
                "expiresAt" to 0.json(),
                "wsUrl" to "wss://cloud.example/other?token=leak".json(),
            )) {
            assertFails {
                CloudGateway.validate(
                    kotlinx.serialization.json.JsonObject(ticket + (key to value)),
                    "workspace",
                    CloudGateway.RUST,
                )
            }
        }
        assertFails { CloudGateway.protocol(obj("rpcProtocol" to "unknown".json())) }
    }
}
