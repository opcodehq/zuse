package sh.zuse.core

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import kotlinx.serialization.json.*

/**
 * Folds a host list watch: a full list first, then only the rows that changed. Hosts without keyed
 * updates send the full list every time, which also folds.
 */
class KeyedRows(private val key: String) {
    var rows: List<JsonElement> = emptyList()
        private set

    /** Applies one frame, or leaves the rows untouched and throws when it doesn't fit them. */
    fun apply(frame: JsonElement) {
        if (frame is JsonArray) {
            rows = frame.toList()
            return
        }
        (frame.field("reset") as? JsonArray)?.let {
            rows = it.toList()
            return
        }
        val removed = frame.array("remove").mapNotNull { (it as? JsonPrimitive)?.contentOrNull }.toSet()
        val ids = mutableListOf<String>()
        val byId = HashMap<String, JsonElement>()
        for (row in rows) {
            val id = row.text(key) ?: throw mismatch()
            if (byId.containsKey(id)) throw mismatch()
            byId[id] = row
            if (id !in removed) ids += id
        }
        removed.forEach(byId::remove)
        for (row in frame.array("upsert")) {
            val id = row.text(key) ?: throw mismatch()
            if (byId.put(id, row) == null) ids += id
        }
        var order: List<String> = ids
        (frame.field("order") as? JsonArray)?.let { given ->
            val next = given.mapNotNull { (it as? JsonPrimitive)?.contentOrNull }
            if (next.size != ids.size || next.toSet() != ids.toSet()) throw mismatch()
            order = next
        }
        if (frame.long("count") != order.size.toLong()) throw mismatch()
        rows = order.mapNotNull(byId::get)
    }

    override fun equals(other: Any?) = other is KeyedRows && other.key == key && other.rows == rows

    override fun hashCode() = rows.hashCode()

    companion object {
        const val MISMATCH = "The list changed unexpectedly."

        private fun mismatch() = ListMismatch()
    }
}

/** A list frame that doesn't fit the rows held; the list is read again from the start. */
class ListMismatch : ClientException(KeyedRows.MISMATCH)

/**
 * One of the host's lists (chats, projects, running work), kept current over a single
 * subscription for as long as the connection lives. Emits the full rows after every change. A
 * frame that doesn't fit what is held starts over from a full list; the flow ends when the
 * connection does.
 */
fun RpcClient.liveRows(method: String, key: String): Flow<List<JsonElement>> = flow {
    while (true) {
        val fold = KeyedRows(key)
        var fitted = false
        try {
            stream(method, obj("delta" to true.json())).collect { frame ->
                fold.apply(frame)
                fitted = true
                emit(fold.rows)
            }
            return@flow
        } catch (lost: ListMismatch) {
            if (!fitted) throw lost
        }
    }
}
