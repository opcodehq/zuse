package sh.zuse.android

import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import sh.zuse.core.*
import sh.zuse.core.WidgetShelf.Shown

/**
 * The widgets agents made that this phone can put on the Home Screen: those of the computers it
 * connects to, and those a person added from a cloud chat. They change while Zuse is open here.
 */
class HomeWidgets(private val app: ZuseApplication) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val changing = Mutex()

    var all by mutableStateOf(emptyList<AgentWidget>())
        private set

    /** Why the last removal didn't happen. */
    var problem by mutableStateOf<String?>(null)

    /** The person's own computers by key, with a connection to those that have one. */
    var computers: () -> Map<String, RpcClient?> = { emptyMap() }

    /** The computer whose chat is open; null for a cloud chat. */
    var openComputer: () -> String? = { null }

    /** Asks every connected computer for its widgets. */
    fun refresh() = computers().forEach { (computer, client) -> if (client != null) connected(computer, client) }

    /** A computer from before this doesn't know the method. */
    fun connected(computer: String, client: RpcClient) {
        scope.launch {
            try {
                val widgets = client.call("ListPhoneWidgets").array("widgets").filterIsInstance<JsonObject>()
                change { it.replace(computer, widgets) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                Log.i("zuse-widgets", "Not listed: ${failure.message}")
            }
        }
    }

    /** Whether the Home Screen lets an app offer it a widget. */
    val canAdd: Boolean
        get() = AppWidgetManager.getInstance(app)?.isRequestPinAppWidgetSupported == true

    /** Asks the person to put one from the open chat on the Home Screen. */
    fun add(json: JsonObject) = pin { it.choose(json, openComputer() ?: WidgetShelf.CLOUD) }

    /** The same for one this phone has. */
    fun add(widget: AgentWidget) = pin { it.choose(widget.id) }

    private fun pin(choose: (WidgetShelf) -> WidgetShelf) {
        scope.launch {
            change(change = choose)
            val preview = Bundle()
            shelf().next?.let {
                preview.putParcelable(AppWidgetManager.EXTRA_APPWIDGET_PREVIEW, AgentHomeWidget.views(app, 0, Shown.Widget(it), 340f))
            }
            AppWidgetManager.getInstance(app)
                ?.requestPinAppWidget(ComponentName(app, AgentHomeWidget::class.java), preview, null)
        }
    }

    /** A chat shows this widget: one that is here takes over what is new in it. */
    fun saw(json: JsonObject) {
        scope.launch { change { it.update(json) } }
    }

    /** Computers were removed, or the account signed out. */
    suspend fun forget(from: (source: String) -> Boolean) = change { it.forget(from) }

    /** Deletes a widget on its computer too, so that has to be connected. */
    suspend fun delete(widget: AgentWidget) {
        val source = shelf().source(widget.id)
        val known = computers()
        if (source in known) {
            val client = known[source]
            if (client == null) {
                problem = "The computer that made this widget isn’t connected."
                return
            }
            try {
                client.call("DeletePhoneWidget", obj("id" to widget.id.json()))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                problem = failure.message ?: "Try again in a moment."
                return
            }
        }
        change { it.remove(widget.id) }
    }

    /** Opens a link tapped on the Home Screen, if an agent put it on that widget. */
    fun open(tapped: Uri) {
        val link = tapped.getQueryParameter("link") ?: return
        scope.launch {
            if (shelf().widget(tapped.lastPathSegment.orEmpty())?.opens(link) != true) return@launch
            runCatching {
                app.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
        }
    }

    /** For the debug preview. */
    internal fun showSamples() {
        scope.launch { change { it.replace("preview", WidgetSamples.widgets) } }
    }

    // On the Home Screen

    suspend fun shelf(): WidgetShelf =
        app.vault.read(SHELF)?.let { runCatching { WireJson.decodeFromString<WidgetShelf>(it) }.getOrNull() }
            ?: WidgetShelf()

    suspend fun place(place: Int, widget: AgentWidget) = change { it.place(place, widget.id) }

    /** Android asked for the widgets to be drawn, or took some away. */
    fun redraw(removed: List<Int> = emptyList()): Job =
        scope.launch { change(alwaysDraw = true) { it.clear(removed) } }

    private suspend fun change(alwaysDraw: Boolean = false, change: (WidgetShelf) -> WidgetShelf) =
        changing.withLock {
            val before = shelf()
            val shelf = change(before).placeNew(AgentHomeWidget.places(app))
            if (shelf != before) app.vault.write(SHELF, WireJson.encodeToString(shelf))
            all = shelf.all
            if (shelf != before || alwaysDraw) AgentHomeWidget.draw(app, shelf)
        }

    private companion object {
        const val SHELF = "home-widgets"
    }
}
