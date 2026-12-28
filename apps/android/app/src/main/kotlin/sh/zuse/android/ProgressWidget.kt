package sh.zuse.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.SystemClock
import android.text.format.DateFormat
import android.util.SizeF
import android.view.Gravity
import android.view.View
import android.widget.RemoteViews
import java.util.Date
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressUpdate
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
        options: android.os.Bundle,
    ) = onUpdate(context, manager, intArrayOf(id))

    companion object {
        /** How many chats fit in a height. One has no room for the line that sums them up. */
        private val ROWS = mapOf(48f to 1, 118f to 2, 151f to 3)

        suspend fun redraw(context: Context) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            val widget = ComponentName(context, ProgressWidget::class.java)
            val ids = manager.getAppWidgetIds(widget)
            if (ids.isEmpty()) return
            val now = System.currentTimeMillis()
            val update = (context.applicationContext as ZuseApplication).progress.latest()
            val shown = update?.shown(now) ?: Shown.Nothing
            ids.forEach { id ->
                val views =
                    if (Build.VERSION.SDK_INT >= 31)
                        RemoteViews(ROWS.entries.associate { (high, rows) -> SizeF(110f, high) to views(context, shown, rows, now) })
                    else {
                        val height = manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT)
                        views(context, shown, ROWS.entries.lastOrNull { height >= it.key }?.value ?: 1, now)
                    }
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

        internal fun views(context: Context, shown: Shown, rows: Int, now: Long): RemoteViews {
            val views = RemoteViews(context.packageName, R.layout.widget_progress)
            views.removeAllViews(R.id.chats)
            val picture = (shown as? Shown.Chats)?.picture
            val chats = picture?.chats?.take(rows).orEmpty()
            val first = chats.firstOrNull()
            val header = rows > 1 || first == null
            views.setInt(R.id.widget, "setGravity", if (rows > 1 && first != null) Gravity.TOP else Gravity.CENTER_VERTICAL)
            views.setTextViewText(
                R.id.summary,
                when (shown) {
                    is Shown.Chats -> shown.picture.summary
                    Shown.Nothing -> "Nothing running"
                    Shown.Outdated -> "Open Zuse for the latest"
                },
            )
            views.setViewVisibility(R.id.header, if (header) View.VISIBLE else View.GONE)
            val more = (picture?.running ?: 0) - chats.count { it.state.live }
            views.setViewVisibility(R.id.more, if (more > 0) View.VISIBLE else View.GONE)
            views.setTextViewText(R.id.more, "+$more more")
            chats.forEach { chat ->
                views.addView(R.id.chats, row(context, chat, (shown as Shown.Chats).asOf, now))
            }
            views.setOnClickPendingIntent(R.id.widget, openChatIntent(context, first))
            return views
        }

        private fun row(context: Context, chat: ProgressChat, asOf: Long?, now: Long): RemoteViews {
            val row = RemoteViews(context.packageName, R.layout.widget_progress_row)
            row.setTextViewText(R.id.title, chat.name)
            row.setImageViewResource(
                R.id.state,
                when (chat.state) {
                    ProgressState.Waiting -> R.drawable.progress_waiting
                    ProgressState.Working -> R.drawable.progress_working
                    ProgressState.Failed -> R.drawable.progress_failed
                    ProgressState.Done -> R.drawable.progress_done
                },
            )
            row.setContentDescription(R.id.state, chat.state.text)
            val counts = chat.state == ProgressState.Working && asOf == null
            row.setViewVisibility(R.id.time, if (counts) View.VISIBLE else View.GONE)
            row.setViewVisibility(R.id.detail, if (counts) View.GONE else View.VISIBLE)
            if (counts) row.setChronometer(R.id.time, SystemClock.elapsedRealtime() - (now - chat.since), null, true)
            else
                row.setTextViewText(
                    R.id.detail,
                    when (chat.state) {
                        ProgressState.Waiting -> "Needs you"
                        ProgressState.Failed -> "Failed"
                        ProgressState.Done -> "Finished"
                        ProgressState.Working -> "at " + DateFormat.getTimeFormat(context).format(Date(asOf ?: now))
                    },
                )
            val waits = chat.state == ProgressState.Waiting
            row.color(context, R.id.detail, "setTextColor", if (waits) R.color.widget_waiting else R.color.widget_quiet)
            row.setOnClickPendingIntent(R.id.row, openChatIntent(context, chat))
            return row
        }
    }
}
