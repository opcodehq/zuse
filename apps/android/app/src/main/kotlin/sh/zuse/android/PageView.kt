package sh.zuse.android

import android.annotation.SuppressLint
import android.webkit.*
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.CancellationException
import sh.zuse.core.*

/** A web page an agent made, read from its computer and drawn where the reply mentions it. */
@Composable
fun AgentPage(path: String) {
    val panes = LocalChatPanes.current
    val client = panes?.workspace?.paneClient
    val name = ToolPresentation.fileName(path)
    var source by remember(path) { mutableStateOf<String?>(null) }
    var error by remember(path) { mutableStateOf<String?>(null) }
    var attempt by remember(path) { mutableIntStateOf(0) }
    LaunchedEffect(path, client, attempt) {
        if (source != null) return@LaunchedEffect
        error = null
        if (client == null || panes == null) {
            error = "Shown once your computer is connected"
            return@LaunchedEffect
        }
        try {
            val text = WorkspaceFiles(client, panes.chatId).bytes(path).toString(Charsets.UTF_8)
            if (text.length > AgentPages.LIMIT) error = "This page is too large to show here."
            else source = text
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            error = failure.message ?: "Couldn't load this page"
        }
    }
    val page = source
    if (page == null) {
        MediaRow(
            ZuseIcons.Document,
            name,
            error,
            busy = error == null,
            action = "Retry".takeIf { error != null && client != null },
            onClick = { attempt += 1 }.takeIf { error != null },
        )
        return
    }
    var expanded by remember { mutableStateOf(false) }
    var height by remember(path) { mutableIntStateOf(160) }
    Column {
        PageSurface(
            page,
            name,
            Modifier.fillMaxWidth().height(height.coerceIn(32, 2048).dp),
        ) {
            height = it
        }
        TextButton(onClick = { expanded = true }) { Text("Open full screen") }
    }
    if (expanded)
        Dialog({ expanded = false }, DialogProperties(usePlatformDefaultWidth = false)) {
            Surface(Modifier.fillMaxSize()) {
                Column {
                    PaneHeader(name, actions = { RoundIconButton(ZuseIcons.Close, "Close page", { expanded = false }) })
                    PageSurface(page, name, Modifier.weight(1f).fillMaxWidth().padding(horizontal = 12.dp), scrolls = true) {}
                }
            }
        }
}

/**
 * Runs the page with nothing around it: no network, no files, no origin, no way to the app. All it
 * can say is how tall it is, in its title.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun PageSurface(source: String, name: String, modifier: Modifier, scrolls: Boolean = false, onHeight: (Int) -> Unit) {
    val dark = isZuseDarkTheme()
    val context = LocalContext.current
    var failed by remember(source) { mutableStateOf(false) }
    val height by rememberUpdatedState(onHeight)
    if (failed) {
        MediaRow(ZuseIcons.Document, name, "This page stopped. It may need more memory than this phone gives it.")
        return
    }
    val page =
        remember(source, dark) {
            AgentPages.document(
                source,
                dark,
                context.assets.open("native/visualization.css").bufferedReader().use { it.readText() },
                context.assets.open("native/visualization-charts.js").bufferedReader().use { it.readText() },
            )
        }
    // A new theme draws the page again, in its colors.
    key(page) {
        AndroidView(
            factory = {
                WebView(it).apply {
                    setBackgroundColor(android.graphics.Color.TRANSPARENT)
                    settings.javaScriptEnabled = true
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    settings.domStorageEnabled = false
                    settings.blockNetworkLoads = true
                    settings.setGeolocationEnabled(false)
                    settings.mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                    CookieManager.getInstance().setAcceptThirdPartyCookies(this, false)
                    isVerticalScrollBarEnabled = scrolls
                    webChromeClient =
                        object : WebChromeClient() {
                            override fun onReceivedTitle(view: WebView, title: String?) {
                                AgentPages.height(title)?.let(height)
                            }

                            override fun onJsAlert(view: WebView, url: String?, message: String?, result: JsResult): Boolean =
                                true.also { result.cancel() }

                            override fun onJsConfirm(view: WebView, url: String?, message: String?, result: JsResult): Boolean =
                                true.also { result.cancel() }

                            override fun onJsPrompt(
                                view: WebView,
                                url: String?,
                                message: String?,
                                default: String?,
                                result: JsPromptResult,
                            ): Boolean = true.also { result.cancel() }
                        }
                    webViewClient =
                        object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest) = true

                            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
                                if (request.url.scheme == "data" || request.url.scheme == "blob") null
                                else
                                    WebResourceResponse(
                                        "text/plain",
                                        "UTF-8",
                                        403,
                                        "Blocked",
                                        emptyMap(),
                                        java.io.ByteArrayInputStream(ByteArray(0)),
                                    )

                            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                                failed = true
                                return true
                            }
                        }
                    var loaded = false
                    addOnLayoutChangeListener { _, left, top, right, bottom, _, oldTop, _, oldBottom ->
                        if (!loaded && right > left) {
                            loaded = true
                            // Only now does the page know how wide it is. Without a base address it has
                            // no origin to call its own.
                            loadDataWithBaseURL(null, page, "text/html", "UTF-8", null)
                        } else if (bottom - top != oldBottom - oldTop) {
                            // A taller view shows what it had until the page paints again.
                            postVisualStateCallback(0, object : WebView.VisualStateCallback() {
                                override fun onComplete(requestId: Long) = postInvalidateOnAnimation()
                            })
                        }
                    }
                }
            },
            onRelease = { view ->
                view.stopLoading()
                view.webChromeClient = null
                view.webViewClient = WebViewClient()
                view.loadUrl("about:blank")
                view.destroy()
            },
            modifier = modifier.clipToBounds().semantics { contentDescription = name },
        )
    }
}
