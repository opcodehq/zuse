package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.*

class WorkspaceBrowserTests {
    @Test
    fun `a broken repository preserves other projects and its cursor for retry`() = runTest {
        val calls = mutableListOf<Pair<String, JsonObject>>()
        val browser =
            WorkspaceBrowser(
                call = { method, payload ->
                    calls += method to payload
                    when (method) {
                        "EngineInfo" -> obj("deviceId" to "here".json())
                        "GetChangeRequestRepository" ->
                            when (payload.text("cwd")) {
                                "/one",
                                "/duplicate" -> "team/one".json()
                                "/two" -> "team/two".json()
                                else -> error("A remote computer’s project was queried")
                            }
                        "ListChangeRequestPage" ->
                            when (payload.text("repository")) {
                                "team/one" ->
                                    obj(
                                        "items" to
                                            JsonArray(
                                                listOf(
                                                    obj(
                                                        "url" to
                                                            "https://github.com/team/one/pull/1"
                                                                .json()
                                                    ),
                                                    obj(
                                                        "url" to
                                                            "https://github.com/team/one/pull/1"
                                                                .json()
                                                    ),
                                                    obj(),
                                                )
                                            ),
                                        "nextCursor" to "next-one".json(),
                                    )
                                else -> error("GitHub unavailable")
                            }
                        else -> error(method)
                    }
                },
                snapshot = {
                    JsonArray(
                        listOf("/one", "/duplicate", "/two", "/remote").map { path ->
                            obj(
                                "deviceId" to (if (path == "/remote") "other" else "here").json(),
                                "path" to path.json(),
                            )
                        }
                    )
                },
            )
        val page = browser.pullRequests("reviewing", true)
        assertEquals(1, page.items.size)
        assertEquals(mapOf("team/one" to "next-one"), page.cursors)
        assertEquals(setOf("team/two"), page.failures.keys)
        val pages = calls.filter { it.first == "ListChangeRequestPage" }
        assertEquals(2, pages.size)
        assertTrue(
            pages.all { it.second.text("filter") == "reviewing" && it.second.flag("refresh") }
        )
        calls.clear()
        val next =
            browser.pullRequests(
                "reviewing",
                false,
                mapOf("team/one" to "next-one", "team/two" to "retry-two"),
            )
        assertEquals("retry-two", next.cursors["team/two"])
        assertTrue(calls.all { it.first == "ListChangeRequestPage" })
        assertEquals("next-one", calls.first().second.text("after"))
    }

    @Test
    fun `leaving a tab cancels reads without treating cancellation as a failed repository`() =
        runTest {
            val browser =
                WorkspaceBrowser(
                    call = { _, _ -> throw CancellationException("Tab closed") },
                    snapshot = { error("Not reached") },
                )
            assertFailsWith<CancellationException> {
                browser.pullRequests("all", false, mapOf("team/one" to "cursor"))
            }
        }

    @Test
    fun `old engines explain missing Zappers and malformed rows do not break a list`() = runTest {
        var supported = false
        var watched = false
        val browser =
            WorkspaceBrowser(
                call = { _, _ ->
                    obj(
                        "capabilities" to
                            JsonArray(if (supported) listOf("zappers.v1".json()) else emptyList())
                    )
                },
                snapshot = {
                    watched = true
                    JsonArray(
                        listOf(
                            JsonNull,
                            obj("id" to "bad".json()),
                            obj("id" to "good".json(), "config" to obj()),
                            obj("id" to "good".json(), "config" to obj()),
                        )
                    )
                },
            )
        assertFailsWith<IllegalStateException> { browser.zappers() }
        assertFalse(watched)
        supported = true
        assertEquals(listOf("good"), browser.zappers().map { it.text("id") })
    }
}
