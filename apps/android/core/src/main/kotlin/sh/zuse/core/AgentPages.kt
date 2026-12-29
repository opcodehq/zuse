package sh.zuse.core

/** A web page an agent made, set in a document that keeps it to itself. */
object AgentPages {
    /** What desktop draws at most. */
    const val LIMIT = 256_000

    private const val POLICY =
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; " +
            "connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

    private val colors =
        mapOf(
            false to "--bg: #f7f7f5; --text: #171716; --muted: #686862; --accent: #486900; --panel: #ffffff; --border: #dcdcd8;",
            true to "--bg: #0f0f0f; --text: #ededeb; --muted: #aaaaa4; --accent: #89ca21; --panel: #1f1f1f; --border: #323232;",
        )

    /** [source] after the policy, the theme and [styles], which come first so it can't lift them. */
    fun document(source: String, dark: Boolean, styles: String, charts: String): String {
        val scheme = if (dark) "dark" else "light"
        return "<!doctype html><html data-theme=\"$scheme\"><head>" +
            "<meta http-equiv=\"Content-Security-Policy\" content=\"$POLICY\"><meta charset=\"utf-8\">" +
            "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">" +
            "<style>:root { color-scheme: $scheme; ${colors[dark]} }\n$styles</style>" +
            "<script>$charts\n$REPORT</script></head><body>" +
            source.replace(leading, "") +
            "</body></html>"
    }

    /** The height in a page's title, in points. A page that names itself says nothing. */
    fun height(title: String?): Int? =
        title?.takeIf { it.startsWith(TITLE) }?.removePrefix(TITLE)?.toIntOrNull()?.takeIf { it in 1..100_000 }

    private const val TITLE = "zuse-height:"

    /** Tags that would close the document it is put in. */
    private val leading = Regex("(?i)<!doctype[^>]*>")

    private const val REPORT =
        "(() => { let last = 0; const report = () => { const height = Math.ceil(document.body.getBoundingClientRect().height);" +
            " if (height === last) return; last = height; document.title = '$TITLE' + height; };" +
            " addEventListener('DOMContentLoaded', () => { new ResizeObserver(report).observe(document.body); report(); }); })();"
}
