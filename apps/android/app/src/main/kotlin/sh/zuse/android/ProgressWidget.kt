package sh.zuse.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.util.SizeF
import android.util.TypedValue
import android.view.View
import android.widget.RemoteViews
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import sh.zuse.core.ProgressUpdate.Shown

/** Running chats on the Home Screen. */
class ProgressWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        val pending = goAsync()
        CoroutineScope(Dispatchers.Default).launch {
            try {
                redraw(context)
            } finally {
                pending.finish()
            }
        }
    }

    override fun onAppWidgetOptionsChanged(
        context: Context,
        manager: AppWidgetManager,
        id: Int,
        options: Bundle,
    ) = onUpdate(context, manager, intArrayOf(id))

    companion object {
        suspend fun redraw(context: Context) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            val widget = ComponentName(context, ProgressWidget::class.java)
            val ids = manager.getAppWidgetIds(widget)
            if (ids.isEmpty()) return
            val now = System.currentTimeMillis()
            val update = (context.applicationContext as ZuseApplication).progress.latest()
            val shown = update?.shown(now) ?: Shown.Nothing
            ids.forEach { id ->
                val views = fitting(manager.getAppWidgetOptions(id)) { views(context, shown, it, now) }
                manager.updateAppWidget(id, views)
            }
            ages(context, widget, ids, update?.nextChange(now))
        }

        /** Draws it again when what it says stops being true. Nothing wakes the phone for it. */
        private fun ages(context: Context, widget: ComponentName, ids: IntArray, at: Long?) {
            val redraw =
                PendingIntent.getBroadcast(
                    context,
                    0,
                    Intent(AppWidgetManager.ACTION_APPWIDGET_UPDATE)
                        .setComponent(widget)
                        .putExtra(AppWidgetManager.EXTRA_APPWIDGET_IDS, ids),
                    PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                )
            val alarms = context.getSystemService(AlarmManager::class.java)
            if (at == null) alarms.cancel(redraw) else alarms.set(AlarmManager.RTC, at, redraw)
        }

        /** Pictures for a place of exactly [size], in dp. */
        internal fun views(context: Context, shown: Shown, size: SizeF, now: Long): RemoteViews {
            val views = RemoteViews(context.packageName, R.layout.widget_progress)
            views.removeAllViews(R.id.widget)
            // A small one, or one that is a single line, is its tile and nothing else.
            val margin = if (size.width < ProgressPictures.SMALL || size.height < 72) 0f else MARGIN
            val width = size.width - 2 * margin
            val height = size.height - 2 * margin
            val news = shown as? Shown.Chats
            val parts =
                news?.let { ProgressPictures(context, it.picture, it.asOf, now).parts(width, height) }.orEmpty().ifEmpty {
                    val text = if (shown == Shown.Outdated) "Open Zuse for the latest" else "Nothing running"
                    listOf(ProgressPictures.message(context, text, width, height))
                }
            if (margin == 0f) views.setInt(R.id.widget, "setBackgroundResource", 0)
            val edge = context.px(margin)
            views.setViewPadding(R.id.widget, edge, edge, edge, edge)
            parts.forEachIndexed { at, part -> views.addView(R.id.widget, view(context, part, at > 0, now)) }
            views.setOnClickPendingIntent(R.id.widget, openChatIntent(context, news?.picture?.chats?.firstOrNull()))
            return views
        }

        private fun view(context: Context, part: ProgressPart, below: Boolean, now: Long): RemoteViews {
            val view = RemoteViews(context.packageName, R.layout.widget_progress_part)
            view.setImageViewBitmap(R.id.picture, part.picture)
            view.setContentDescription(R.id.picture, part.spoken)
            view.setViewPadding(R.id.part, 0, if (below) context.px(ProgressPictures.GAP) else 0, 0, 0)
            if (part.chat != null) view.setOnClickPendingIntent(R.id.part, openChatIntent(context, part.chat))
            val clock = part.clock
            if (clock == null) return view
            // One that hangs from the top at the right, and one that stands at the foot at the left:
            // before Android 12 the Home Screen can't move a text inside its place.
            val time = if (clock.atFoot) R.id.time_at_foot else R.id.time
            val size = clock.size * WidgetSheet.scale(context)
            view.setViewVisibility(time, View.VISIBLE)
            view.setChronometer(time, SystemClock.elapsedRealtime() - (now - clock.since), null, true)
            view.setTextViewTextSize(time, TypedValue.COMPLEX_UNIT_DIP, size)
            view.setTextColor(time, clock.color)
            val x = context.px(clock.x)
            if (clock.atFoot) view.setViewPadding(time, x, 0, 0, part.picture.height - context.px(clock.y))
            else view.setViewPadding(time, 0, context.px(clock.y - size * .59f), part.picture.width - x, 0)
            return view
        }

        private const val MARGIN = 8f
    }
}

internal fun Context.px(dp: Float): Int = (dp * resources.displayMetrics.density).roundToInt()

/** Every size the Home Screen may show the widget in, upright and turned, in dp. */
internal fun sizes(options: Bundle): List<SizeF> {
    if (Build.VERSION.SDK_INT >= 31)
        @Suppress("DEPRECATION")
        options.getParcelableArrayList<SizeF>(AppWidgetManager.OPTION_APPWIDGET_SIZES)?.let { if (it.isNotEmpty()) return it }
    fun side(name: String, otherwise: Int) = options.getInt(name).let { if (it > 0) it else otherwise }.toFloat()
    val upright =
        SizeF(side(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 340), side(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 150))
    val turned =
        SizeF(side(AppWidgetManager.OPTION_APPWIDGET_MAX_WIDTH, 340), side(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT, 150))
    return listOf(upright, turned)
}

/** Drawn for every size there is. */
internal fun fitting(options: Bundle, draw: (SizeF) -> RemoteViews): RemoteViews {
    val sizes = sizes(options).distinct()
    return when {
        sizes.size == 1 -> draw(sizes[0])
        Build.VERSION.SDK_INT >= 31 -> RemoteViews(sizes.associateWith(draw))
        else -> RemoteViews(draw(sizes[1]), draw(sizes[0]))
    }
}
