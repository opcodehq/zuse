package sh.zuse.core

/** One page of a tool's full output (or `.diff` JSON) that the host keeps beside the transcript. */
data class ToolOutputPage(val text: String, val next: Long, val total: Long, val done: Boolean)

object ToolBlobs {
    suspend fun page(reference: String, offset: Long = 0, rpc: RpcClient): ToolOutputPage {
        val page =
            rpc.call(
                "FetchToolBlob",
                obj(
                    "blobRef" to reference.json(),
                    "offset" to offset.json(),
                    "limit" to 65_536.json(),
                ),
            )
        val text = page.text("text")
        val next = page.long("nextOffset")
        val total = page.long("totalBytes")
        if (text == null || next == null || total == null || next < offset || next > total)
            throw ClientException("The host sent an unreadable tool output.")
        return ToolOutputPage(text, next, total, page.flag("done"))
    }

    /** The whole blob, following pages until the host reports it done. */
    suspend fun read(reference: String, rpc: RpcClient, maximumBytes: Long = 8L * 1024 * 1024): String {
        val text = StringBuilder()
        var offset = 0L
        while (true) {
            val page = page(reference, offset, rpc)
            text.append(page.text)
            if (page.done || page.next >= page.total) return text.toString()
            if (page.next <= offset) throw ClientException("The host stopped sending the change.")
            if (page.next > maximumBytes) throw ClientException("This change is too large to show.")
            offset = page.next
        }
    }

    /** A finished subagent's conversation, put away as one file beside its chat. */
    fun subagentReference(id: String): String {
        val chat = id.substringBefore("--sub--")
        return "$chat/$id"
    }
}
