package sh.zuse.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject

/**
 * The widgets agents made that this phone knows, and where they are on the Home Screen. They are
 * kept as they came, so a newer version of the app can draw more of them. Every change is a new
 * shelf, equal to the old one when nothing changed.
 */
@Serializable
data class WidgetShelf(
    private val kept: List<Kept> = emptyList(),
    /** The one the person last asked to add: a new Home Screen widget starts with it. */
    private val chosen: String? = null,
    /** Android's numbers for the Home Screen widgets, with what each shows. */
    private val placed: Map<Int, String> = emptyMap(),
) {
    @Serializable
    data class Kept(
        /** The key of the computer that has it, or [CLOUD]. */
        val source: String,
        val json: JsonObject,
    ) {
        val widget: AgentWidget?
            get() = AgentWidget.read(json)
    }

    /** The last saved first. */
    val all: List<AgentWidget>
        get() =
            kept
                .mapNotNull { it.widget }
                .sortedWith(compareByDescending<AgentWidget> { it.updatedAt }.thenByDescending { it.id })
                .distinctBy { it.id }

    fun widget(id: String): AgentWidget? = all.firstOrNull { it.id == id }

    fun source(id: String): String? = kept.firstOrNull { it.widget?.id == id }?.source

    /** Everything a computer has now: what it deleted is gone here too. */
    fun replace(source: String, widgets: List<JsonObject>): WidgetShelf =
        copy(kept = kept.filterNot { it.source == source } + widgets.map { Kept(source, it) })

    /** Takes over a widget a chat shows, when it is newer than the one here. */
    fun update(json: JsonObject): WidgetShelf {
        val widget = AgentWidget.read(json) ?: return this
        return copy(
            kept =
                kept.map { old ->
                    val here = old.widget
                    if (here?.id == widget.id && here.updatedAt < widget.updatedAt) old.copy(json = json) else old
                }
        )
    }

    /** The person wants this one on the Home Screen. */
    fun choose(json: JsonObject, source: String): WidgetShelf {
        val widget = AgentWidget.read(json) ?: return this
        val updated = update(json).copy(chosen = widget.id)
        return if (widget(widget.id) != null) updated else updated.copy(kept = updated.kept + Kept(source, json))
    }

    fun choose(id: String): WidgetShelf = copy(chosen = id)

    fun remove(id: String): WidgetShelf = copy(kept = kept.filterNot { it.widget?.id == id })

    /** Computers were removed, or the account signed out. */
    fun forget(from: (source: String) -> Boolean): WidgetShelf = copy(kept = kept.filterNot { from(it.source) })

    // On the Home Screen

    /** Puts a widget in one of Android's places. */
    fun place(place: Int, id: String): WidgetShelf = copy(placed = placed + (place to id))

    /** What a new place starts with: the widget the person last chose, or the last saved. */
    val next: AgentWidget?
        get() = chosen?.let(::widget) ?: all.firstOrNull()

    fun placeNew(places: Collection<Int>): WidgetShelf {
        val first = next ?: return this
        return copy(placed = places.associateWith { first.id } + placed)
    }

    /** The person took these off the Home Screen. */
    fun clear(places: Collection<Int>): WidgetShelf = copy(placed = placed - places.toSet())

    /** What a place shows. */
    fun at(place: Int): Shown {
        val id = placed[place] ?: return Shown.Nothing
        return widget(id)?.let(Shown::Widget) ?: Shown.Gone
    }

    sealed interface Shown {
        data class Widget(val widget: AgentWidget) : Shown

        /** No agent has made one yet. */
        data object Nothing : Shown

        /** It was deleted, or its computer was removed. */
        data object Gone : Shown
    }

    companion object {
        /** Cloud chats have no computer to ask for their widgets: those a person adds are kept. */
        const val CLOUD = "cloud"
    }
}
