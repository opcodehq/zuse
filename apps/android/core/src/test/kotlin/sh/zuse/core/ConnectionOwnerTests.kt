package sh.zuse.core

import kotlin.test.*
import kotlinx.serialization.json.*

class ConnectionOwnerTests {
    private fun at(seconds: Double) = (seconds * 1000).toLong()

    private fun open(repairsItself: Boolean) =
        ConnectionOwner().apply {
            opening(15_000, at(0.0))
            opened(repairsItself, at(1.0))
        }

    @Test
    fun aSlowAttemptIsAbandonedOnceAndTriedAgain() {
        val owner = ConnectionOwner()
        owner.opening(15_000, at(0.0))
        assertNull(owner.due(at(14.0)))
        owner.progressed(at(14.0))
        assertNull(owner.due(at(15.0)))
        assertEquals(ConnectionOwner.Step.Abandon, owner.due(at(29.0)))
        assertEquals(ConnectionOwner.Phase.Waiting, owner.phase)
        // The first retry follows at once.
        assertEquals(ConnectionOwner.Step.Dial, owner.due(at(29.0)))
        assertNull(owner.due(at(29.0)))
    }

    @Test
    fun aConnectionThatRepairsItselfIsNeverSecondGuessed() {
        val owner = open(repairsItself = true)
        assertNull(owner.wakeAt)
        owner.leftForeground()
        assertNull(owner.cameToForeground())
        assertNull(owner.networkChanged(available = false))
        assertNull(owner.networkChanged(available = true))
        assertEquals(ConnectionOwner.Phase.Open, owner.phase)
        // Only its giving up opens another.
        owner.failed(at(650.0))
        assertEquals(ConnectionOwner.Step.Dial, owner.due(at(650.0)))
    }

    @Test
    fun anOrdinaryConnectionIsCheckedAndReplacedAfterTwoMisses() {
        val owner = open(repairsItself = false)
        assertEquals(ConnectionOwner.Step.Check(5_000), owner.due(at(11.0)))
        owner.answered(at(11.0))
        assertEquals(ConnectionOwner.Step.Check(5_000), owner.due(at(21.0)))
        assertNull(owner.silent(at(26.0)))
        assertEquals(ConnectionOwner.Step.Check(5_000), owner.due(at(36.0)))
        assertEquals(ConnectionOwner.Step.Dial, owner.silent(at(41.0)))
    }

    @Test
    fun returningOrChangingNetworkGivesAnOrdinaryConnectionOneQuickChance() {
        val owner = open(repairsItself = false)
        owner.leftForeground()
        assertNull(owner.wakeAt)
        assertEquals(ConnectionOwner.Step.Check(2_000), owner.cameToForeground())
        // A single miss after returning replaces it.
        assertEquals(ConnectionOwner.Step.Dial, owner.silent(at(3.0)))
        val other = open(repairsItself = false)
        assertEquals(ConnectionOwner.Step.Check(2_000), other.networkChanged(available = true))
    }

    @Test
    fun retriesBackOffPauseWithoutANetworkAndResumeWhenItReturns() {
        val owner = open(repairsItself = false)
        owner.failed(at(2.0), jitter = 1.0)
        assertEquals(at(2.0), owner.wakeAt)
        assertEquals(ConnectionOwner.Step.Dial, owner.due(at(2.0)))
        owner.opening(15_000, at(2.0))
        owner.failed(at(3.0), jitter = 1.0)
        assertEquals(at(4.0), owner.wakeAt)
        // A second report of the same ending changes nothing.
        owner.failed(at(3.5), jitter = 1.0)
        assertEquals(at(4.0), owner.wakeAt)
        assertNull(owner.networkChanged(available = false))
        assertNull(owner.wakeAt)
        assertEquals(ConnectionOwner.Step.Dial, owner.networkChanged(available = true))
    }

    @Test
    fun eagerRetriesComeAtMostEightSecondsApartAndNeedingTheUserStops() {
        val owner = open(repairsItself = false)
        repeat(6) {
            owner.failed(at(10.0), jitter = 1.25)
            owner.due(at(1000.0))
            owner.opening(15_000, at(10.0))
        }
        owner.failed(at(10.0), jitter = 1.25)
        assertEquals(at(18.0), owner.wakeAt)
        owner.opening(15_000, at(10.0))
        owner.failed(at(11.0), needsUser = true)
        assertEquals(ConnectionOwner.Phase.NeedsUser, owner.phase)
        assertNull(owner.wakeAt)
        owner.closed()
        assertEquals(ConnectionOwner.Phase.Idle, owner.phase)
        owner.failed(at(12.0))
        assertEquals(ConnectionOwner.Phase.Idle, owner.phase)
    }
}

class LiveListTests {
    private fun json(text: String) = WireJson.parseToJsonElement(text)

    @Test
    fun rowsFoldUpdatesOrderAndRemovalAndRejectFramesThatDoNotFit() {
        val list = KeyedRows("id")
        list.apply(json("""{"reset":[{"id":"a","text":"keep"},{"id":"b"}],"count":2}"""))
        list.apply(json("""{"upsert":[{"id":"c"},{"id":"b","status":"running"}],"order":["c","a","b"],"count":3}"""))
        assertEquals(listOf("c", "a", "b"), list.rows.map { it.text("id") })
        assertEquals("keep", list.rows[1].text("text"))
        assertEquals("running", list.rows[2].text("status"))
        list.apply(json("""{"remove":["b"],"count":2}"""))
        val before = list.rows
        assertFailsWith<ListMismatch> { list.apply(json("""{"order":["c","c"],"count":2}""")) }
        assertFailsWith<ListMismatch> { list.apply(json("""{"count":500}""")) }
        assertFailsWith<ListMismatch> { list.apply(json("""{"upsert":[{}],"count":3}""")) }
        assertEquals(before, list.rows)
        // Hosts without keyed updates send the whole list each time.
        list.apply(json("""[{"id":"legacy"}]"""))
        assertEquals(1, list.rows.size)
    }
}

class ComputerRouteTests {
    @Test
    fun bothWaysToReachAComputerShowWithWhatIsInUse() {
        val routes =
            listOf(
                ComputerRoute(RouteClass.Lan, "192.168.1.5"),
                ComputerRoute(RouteClass.Lan, "10.0.0.7", answers = false),
                ComputerRoute(RouteClass.Tailnet, "100.101.102.103", answers = false),
                ComputerRoute(RouteClass.Loopback, "127.0.0.1"),
            )
        val rows = ComputerRouteRow.rows(routes, current = RouteClass.Lan, tailscale = true)
        assertEquals(listOf(RouteClass.Lan, RouteClass.Tailnet), rows.map { it.kind })
        assertEquals(ComputerRouteRow.State.InUse, rows[0].state)
        assertEquals("192.168.1.5 and 1 more", rows[0].addressText)
        assertEquals(ComputerRouteRow.State.NoAnswer, rows[1].state)
        assertEquals(
            ComputerRouteRow.State.NeedsTailscale,
            ComputerRouteRow.rows(routes, null, tailscale = false)[1].state,
        )
        // Known only on Wi-Fi: Tailscale shows as not set up.
        val local = ComputerRouteRow.rows(routes.take(1), null, tailscale = false)
        assertEquals(listOf(ComputerRouteRow.State.Saved, ComputerRouteRow.State.Missing), local.map { it.state })
        assertNull(local[1].addressText)
    }

    @Test
    fun routesAreReadFromTheLinkStatus() {
        assertEquals(
            ComputerRoute(RouteClass.Tailnet, "fd7a:115c:a1e0::1", false),
            ComputerRoute.from("tailnet", "http://[fd7a:115c:a1e0::1]:27657", false),
        )
        assertNull(ComputerRoute.from("teleport", "http://10.0.0.1", true))
        assertNull(ComputerRoute.from("lan", "not a url", true))
    }

    @Test
    fun statusLinesAndTipsSayWhatToDo() {
        val now = 10_000_000_000L
        assertEquals("Connected · Local network · 12 ms", ComputerStatusText.line(ComputerState.Connected, "Local network", 12))
        assertEquals("Connecting…", ComputerStatusText.line(ComputerState.Connecting))
        assertEquals(
            "Can’t reach · last connected 5 min ago",
            ComputerStatusText.line(ComputerState.Unreachable, lastConnected = now - 300_000, now = now),
        )
        assertEquals("Not connected", ComputerStatusText.line(ComputerState.Idle))
        assertEquals("1 hour ago", ComputerStatusText.ago(now - 3_600_000, now))
        assertEquals("yesterday", ComputerStatusText.ago(now - 86_400_000, now))
        assertEquals("3 days ago", ComputerStatusText.ago(now - 3 * 86_400_000L, now))
        assertEquals(
            "Turn on Tailscale on this device, or join the same Wi-Fi as Studio.",
            ComputerStatusText.unreachableTip(setOf(RouteClass.Lan, RouteClass.Tailnet), "Studio", tailscale = false),
        )
        assertEquals(
            "Join the same Wi-Fi as Studio. To reach it from anywhere, set up Tailscale on both devices.",
            ComputerStatusText.unreachableTip(setOf(RouteClass.Lan), "Studio", tailscale = true),
        )
        assertNull(ComputerStatusText.unreachableTip(emptySet(), "Studio", tailscale = true))
        assertTrue(ComputerStatusText.unreachableTip(emptySet(), "Studio", true, usesSsh = true)!!.contains("SSH"))
    }
}

class TailnetConnectTests {
    @Test
    fun publicOrMalformedAddressesAreRefused() {
        for (input in
            listOf(
                "", "example.com", "8.8.8.8", "100.128.0.1", "ftp://whizzy",
                "whizzy/path", "whizzy?x=1", "user@whizzy", "my mac", "my_mac", "-mac", "whizzy:0",
                "whizzy:70000", "100.101.102", "2001:db8::1",
                "https://example.com", "https://8.8.8.8", "https://", "https://user:pass@studio",
                "https://studio/path", "https://studio?x=1", "https://studio#fragment",
                "https://studio:0", "https://studio:70000", "https://my mac",
            )) {
            assertFailsWith<ClientException>(input) { TailnetConnect.baseUrl(input) }
        }
    }

    @Test
    fun namesAndTailnetAddressesBecomeTheComputersAddress() {
        assertEquals("http://whizzy:27657", TailnetConnect.baseUrl(" Whizzy "))
        assertEquals("http://my-mac.tail1234.ts.net:27657", TailnetConnect.baseUrl("https://my-mac.tail1234.ts.net/"))
        assertEquals("http://100.101.102.103:4000", TailnetConnect.baseUrl("100.101.102.103:4000"))
        assertEquals("http://[fd7a:115c:a1e0::1]:27657", TailnetConnect.baseUrl("fd7a:115c:a1e0::1"))
        assertEquals("http://192.168.1.4:27657", TailnetConnect.baseUrl("192.168.1.4"))
    }

    @Test
    fun repliesAreReadIntoRequestsAndTheirState() {
        val request = TailnetConnect.decodeRequest("""{"id":"r1","secret":"s","code":"123 456","status":"pending"}""", 201)
        assertEquals(TailnetConnect.PairRequest("r1", "s", "123 456", null), request)
        assertEquals(
            "http://x/#pair=abc",
            TailnetConnect.decodeRequest("""{"id":"r1","secret":"s","status":"approved","link":"http://x/#pair=abc"}""", 200).link,
        )
        assertEquals(
            "Too many requests are waiting on the computer. Try again in a minute.",
            assertFailsWith<ClientException> { TailnetConnect.decodeRequest("", 429) }.message,
        )
        assertEquals("Nope", assertFailsWith<ClientException> { TailnetConnect.decodeRequest("""{"error":"Nope"}""", 403) }.message)
        assertEquals(TailnetConnect.Status.Expired, TailnetConnect.decodeStatus("", 404))
        assertEquals(TailnetConnect.Status.Pending, TailnetConnect.decodeStatus("""{"status":"pending"}""", 200))
        assertEquals(TailnetConnect.Status.Approved("L"), TailnetConnect.decodeStatus("""{"status":"approved","link":"L"}""", 200))
        assertFailsWith<ClientException> { TailnetConnect.decodeStatus("""{"status":"approved"}""", 200) }
        assertFailsWith<ClientException> { TailnetConnect.decodeHost("""{"service":"other"}""", 200, "studio") }
        val closed =
            assertFailsWith<ClientException> { TailnetConnect.decodeHost("""{"service":"zuse","name":"Studio","requests":false}""", 200, "studio") }
        assertTrue(closed.message!!.startsWith("Studio isn’t taking connection requests"))
        assertEquals("Studio", TailnetConnect.decodeHost("""{"service":"zuse","name":"Studio"}""", 200, "studio").name)
    }
}

class ComputerAccessTests {
    @Test
    fun pairedDevicesListNewestFirstWithoutUnredeemedInvitations() {
        val list =
            PairedDevice.list(
                WireJson.parseToJsonElement(
                    """[{"id":"a","label":"","createdAt":10,"pairedAt":11},
                        {"id":"b","label":"Pixel","createdAt":20,"pairedAt":21},
                        {"id":"c","label":"Pending","createdAt":30,"expiresAt":99}]"""
                )
            )
        assertEquals(listOf("b", "a"), list.map { it.id })
        assertEquals("Paired device", list[1].displayName)
    }

    @Test
    fun anInvitationNeedsAReachableAddressAndAFutureExpiry() {
        val fragment = "#pair=" + java.util.Base64.getUrlEncoder().withoutPadding().encodeToString("""{"v":1}""".toByteArray())
        fun result(origin: String?, expiry: Long) =
            obj(
                "peer" to obj("id" to "p1".json(), "expiresAt" to expiry.json()),
                "fragment" to fragment.json(),
                "origin" to origin?.json(),
            )
        val invitation = PairingInvitation.parse(result("http://192.168.1.5:27657/", 2_000), now = 1_000_000)
        assertEquals("http://192.168.1.5:27657/$fragment", invitation.link)
        assertEquals(2_000_000, invitation.expiresAt)
        assertFailsWith<ClientException> { PairingInvitation.parse(result(null, 2_000), now = 1_000_000) }
        assertFailsWith<ClientException> { PairingInvitation.parse(result("http://192.168.1.5", 900), now = 1_000_000) }
    }
}
