package sh.zuse.core

import kotlinx.coroutines.CancellationException
import kotlinx.serialization.json.*

/** Read contracts shared with the native iOS Zapper and pull-request stores. */
class WorkspaceBrowser(
    private val call: suspend (String, JsonObject) -> JsonElement,
    private val snapshot: suspend (String) -> JsonElement,
) {
    data class Page(
        val items: List<JsonElement>,
        val cursors: Map<String, String> = emptyMap(),
        val failures: Map<String, String> = emptyMap(),
    )

    suspend fun zappers(): List<JsonElement> {
        val info = call("ControlInfo", obj())
        check(info.array("capabilities").any { it == "zappers.v1".json() }) {
            "Update Zuse on your computer to see its Zappers."
        }
        return (snapshot("WatchZappers") as? JsonArray)
            .orEmpty()
            .filter { !it.text("id").isNullOrBlank() && it.field("config") is JsonObject }
            .distinctBy { it.text("id") }
    }

    /** Only this computer's spaces belong in its pull-request list. */
    suspend fun pullRequests(
        filter: String,
        refresh: Boolean,
        after: Map<String, String>? = null,
    ): Page {
        val failures = mutableMapOf<String, String>()
        val repositories =
            if (after != null) after.keys.toList()
            else {
                val identity = call("EngineInfo", obj()).text("deviceId")
                val spaces = (snapshot("WatchSpaces") as? JsonArray).orEmpty()
                val found = mutableListOf<String>()
                for (space in
                    spaces.filter { identity == null || it.text("deviceId") == identity }) {
                    val path = space.text("path")?.takeIf { it.isNotBlank() } ?: continue
                    try {
                        val repository =
                            call("GetChangeRequestRepository", obj("cwd" to path.json()))
                        (repository as? JsonPrimitive)
                            ?.contentOrNull
                            ?.takeIf { it.matches(Regex("[^/\\s]+/[^/\\s]+")) }
                            ?.let(found::add)
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        failures[space.text("name") ?: path] =
                            error.message ?: "Couldn’t read this project."
                    }
                }
                found.distinctBy { it.lowercase() }
            }
        val items = mutableListOf<JsonElement>()
        val cursors = mutableMapOf<String, String>()
        for (repository in repositories) {
            try {
                val page =
                    call(
                        "ListChangeRequestPage",
                        obj(
                            "repository" to repository.json(),
                            "filter" to filter.json(),
                            "refresh" to refresh.json(),
                            "cached" to false.json(),
                            "after" to after?.get(repository)?.json(),
                        ),
                    )
                items += page.array("items").filter { !it.text("url").isNullOrBlank() }
                page
                    .text("nextCursor")
                    ?.takeIf { it.isNotBlank() }
                    ?.let { cursors[repository] = it }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                failures[repository] = error.message ?: "Couldn’t load this repository."
                after?.get(repository)?.let { cursors[repository] = it }
            }
        }
        return Page(items.distinctBy { it.text("url") }, cursors, failures)
    }
}
