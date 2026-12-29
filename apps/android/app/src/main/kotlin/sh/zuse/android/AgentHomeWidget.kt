package sh.zuse.android

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.text.SpannableString
import android.text.Spanned
import android.text.format.DateUtils
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.graphics.Typeface
import android.util.TypedValue
import android.view.View
import android.widget.RemoteViews
import androidx.annotation.ColorRes
import androidx.core.widget.RemoteViewsCompat
import kotlinx.coroutines.Job
import sh.zuse.core.AgentWidget
import sh.zuse.core.AgentWidget.Entry
import sh.zuse.core.AgentWidget.Item
import sh.zuse.core.AgentWidget.Style
import sh.zuse.core.AgentWidget.Tone
import sh.zuse.core.WidgetShelf
import sh.zuse.core.WidgetShelf.Shown

/** Before Android 12 a color stays as it was drawn when the phone goes dark. */
internal fun RemoteViews.color(context: Context, view: Int, method: String, @ColorRes color: Int) =
    if (Build.VERSION.SDK_INT >= 31) setColor(view, method, color) else setInt(view, method, context.getColor(color))

/** A widget an agent made, on the Home Screen. It scrolls when it is taller than its place. */
class AgentHomeWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) = finish(widgets(context).redraw())

    override fun onDeleted(context: Context, ids: IntArray) = finish(widgets(context).redraw(removed = ids.toList()))

    private fun widgets(context: Context) = (context.applicationContext as ZuseApplication).homeWidgets

    /** The app may be stopped once the broadcast is over. */
    private fun finish(drawing: Job) {
        val pending = goAsync()
        drawing.invokeOnCompletion { pending.finish() }
    }

    companion object {
        /** Android's numbers for the ones on the Home Screen. */
        fun places(context: Context): List<Int> =
            AppWidgetManager.getInstance(context)
                ?.getAppWidgetIds(ComponentName(context, AgentHomeWidget::class.java))
                ?.toList()
                .orEmpty()

        fun draw(context: Context, shelf: WidgetShelf) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            places(context).forEach { manager.updateAppWidget(it, views(context, it, shelf.at(it))) }
        }

        internal fun views(context: Context, place: Int, shown: Shown): RemoteViews {
            val views = RemoteViews(context.packageName, R.layout.widget_agent)
            val widget = (shown as? Shown.Widget)?.widget
            views.setTextViewText(R.id.title, widget?.title ?: "Zuse")
            views.setTextViewText(R.id.saved, widget?.let { saved(context, it) }.orEmpty())
            views.setViewVisibility(R.id.message, if (widget == null) View.VISIBLE else View.GONE)
            views.setViewVisibility(R.id.items, if (widget == null) View.GONE else View.VISIBLE)
            views.setTextViewText(
                R.id.message,
                if (shown == Shown.Gone) "This widget was deleted. Tap to pick another."
                else "Ask an agent for a widget, such as one with your open pull requests.",
            )
            views.setOnClickPendingIntent(
                R.id.widget,
                PendingIntent.getActivity(
                    context,
                    place,
                    when {
                        widget != null -> openApp(context).setData(chatLink(widget.chatId))
                        shown == Shown.Gone ->
                            Intent(context, AgentWidgetPicker::class.java)
                                .putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, place)
                        else -> openApp(context)
                    },
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                ),
            )
            if (widget != null) {
                // Android fills in what each line opens, which it can only do in a mutable one.
                val lines = if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                views.setPendingIntentTemplate(
                    R.id.items,
                    PendingIntent.getActivity(
                        context,
                        place,
                        openApp(context).setAction(LINE),
                        PendingIntent.FLAG_UPDATE_CURRENT or lines,
                    ),
                )
                RemoteViewsCompat.setRemoteAdapter(context, views, place, R.id.items, lines(context, widget))
            }
            return views
        }

        private const val LINE = "sh.zuse.android.WIDGET_LINE"

        private fun openApp(context: Context) = Intent(Intent.ACTION_VIEW, null, context, MainActivity::class.java)

        /** Says when, not how long ago, which would stop being true between updates. */
        private fun saved(context: Context, widget: AgentWidget): String =
            DateUtils.formatDateTime(
                context,
                widget.updatedAt,
                DateUtils.FORMAT_SHOW_TIME or
                    if (DateUtils.isToday(widget.updatedAt)) 0
                    else DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_ALL,
            )

        /** Every entry of a list is a line of its own, so a long one scrolls. */
        internal fun lines(context: Context, widget: AgentWidget): RemoteViewsCompat.RemoteCollectionItems {
            val lines = RemoteViewsCompat.RemoteCollectionItems.Builder().setViewTypeCount(LAYOUTS)
            widget.items
                .flatMap { item ->
                    if (item is Item.Entries) item.entries.map { line(context, widget, it) }
                    else listOf(line(context, widget, item))
                }
                .forEachIndexed { index, line -> lines.addItem(index.toLong(), line) }
            return lines.build()
        }

        /** What a tap opens: the link by way of Zuse, or the chat. */
        private fun target(widget: AgentWidget, link: String?): Intent =
            Intent()
                .setData(
                    if (link == null) chatLink(widget.chatId)
                    else
                        Uri.Builder()
                            .scheme("zuse")
                            .authority("widget")
                            .appendPath(widget.id)
                            .appendQueryParameter("link", link)
                            .build()
                )

        private fun line(context: Context, widget: AgentWidget, item: Item): RemoteViews {
            if (item !is Item.Row)
                return draw(context, item).apply {
                    setOnClickFillInIntent(R.id.item, target(widget, (item as? Item.Button)?.link))
                }
            val row = RemoteViews(context.packageName, R.layout.widget_agent_row)
            row.setOnClickFillInIntent(R.id.item, target(widget, null))
            CELLS.forEachIndexed { index, cell ->
                val part = item.items.getOrNull(index)
                row.setViewVisibility(cell, if (part == null) View.GONE else View.VISIBLE)
                if (part == null) return@forEachIndexed
                row.addView(cell, draw(context, part))
                row.setOnClickFillInIntent(cell, target(widget, (part as? Item.Button)?.link))
            }
            return row
        }

        private fun line(context: Context, widget: AgentWidget, entry: Entry): RemoteViews =
            RemoteViews(context.packageName, R.layout.widget_agent_entry).apply {
                val done = entry.done
                setViewVisibility(R.id.check, if (done == null) View.GONE else View.VISIBLE)
                if (done != null) {
                    setImageViewResource(R.id.check, if (done) R.drawable.widget_checked else R.drawable.widget_unchecked)
                    setContentDescription(R.id.check, if (done) "Done" else "Not done")
                }
                // Only what needs a person stands out, and only once.
                val alert = entry.tone.alert
                setTextViewText(R.id.text, if (done == true) entry.text.spanned(StrikethroughSpan()) else entry.text)
                color(
                    context,
                    R.id.text,
                    "setTextColor",
                    when {
                        done == true -> R.color.widget_quiet
                        entry.detail == null -> alert.color(R.color.widget_text)
                        else -> R.color.widget_text
                    },
                )
                setViewVisibility(R.id.detail, if (entry.detail == null) View.GONE else View.VISIBLE)
                setTextViewText(R.id.detail, entry.detail)
                color(context, R.id.detail, "setTextColor", alert.color(R.color.widget_quiet))
                setOnClickFillInIntent(R.id.item, target(widget, entry.link))
            }

        private fun draw(context: Context, item: Item): RemoteViews {
            fun views(layout: Int) = RemoteViews(context.packageName, layout)
            return when (item) {
                is Item.Words ->
                    views(R.layout.widget_agent_text).apply {
                        val title = item.style == Style.Title
                        setTextViewText(R.id.item, if (title) item.text.spanned(StyleSpan(Typeface.BOLD)) else item.text)
                        setTextViewTextSize(
                            R.id.item,
                            TypedValue.COMPLEX_UNIT_SP,
                            when (item.style) {
                                Style.Title -> 19f
                                Style.Body -> 15f
                                Style.Caption -> 13f
                            },
                        )
                        val plain = if (item.style == Style.Caption) R.color.widget_quiet else R.color.widget_text
                        color(context, R.id.item, "setTextColor", item.tone.color(plain))
                    }
                is Item.Number ->
                    views(R.layout.widget_agent_number).apply {
                        setTextViewText(R.id.value, item.value)
                        color(context, R.id.value, "setTextColor", item.tone.color(R.color.widget_text))
                        setTextViewText(R.id.text, item.label)
                    }
                is Item.Gauge ->
                    views(R.layout.widget_agent_gauge).apply {
                        setTextViewText(R.id.text, item.label)
                        setTextViewText(R.id.detail, item.text)
                        // A drawable's level goes to 10,000.
                        setInt(R.id.bar, "setImageLevel", (item.value * 10_000).toInt())
                        color(context, R.id.bar, "setColorFilter", item.tone.alert.color(R.color.widget_text))
                    }
                is Item.Button -> views(R.layout.widget_agent_button).apply { setTextViewText(R.id.text, item.label) }
                // The format has neither inside a row, and a list outside one is lines.
                is Item.Entries, is Item.Row -> views(R.layout.widget_agent_text)
            }
        }

        private val CELLS = listOf(R.id.cell_1, R.id.cell_2, R.id.cell_3, R.id.cell_4)
        /** Text, number, gauge, entry, button and row. */
        private const val LAYOUTS = 6

        @ColorRes
        private fun Tone.color(@ColorRes plain: Int): Int =
            when (this) {
                Tone.Neutral -> plain
                Tone.Good -> R.color.widget_good
                Tone.Warn -> R.color.widget_waiting
                Tone.Bad -> R.color.widget_failed
            }

        private fun String.spanned(span: Any) =
            SpannableString(this).also { it.setSpan(span, 0, length, Spanned.SPAN_INCLUSIVE_INCLUSIVE) }
    }
}
