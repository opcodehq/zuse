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
        /** What fits in a height, in dp. */
        internal enum class Fit(val height: Float, val chats: Int) {
            /** One chat on one line. */
            Line(48f, 1),
            /** One chat, large, and then the others below it. */
            Lead(74f, 1),
            Two(116f, 2),
            Three(154f, 3),
        }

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
                        RemoteViews(Fit.entries.associate { SizeF(110f, it.height) to views(context, shown, it, now) })
                    else {
                        val height = manager.getAppWidgetOptions(id).getInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT)
                        views(context, shown, Fit.entries.lastOrNull { height >= it.height } ?: Fit.Line, now)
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

        internal fun views(context: Context, shown: Shown, fit: Fit, now: Long): RemoteViews {
            val views = RemoteViews(context.packageName, R.layout.widget_progress)
            views.removeAllViews(R.id.lead)
            views.removeAllViews(R.id.chats)
            val news = shown as? Shown.Chats
            val chats = news?.picture?.chats?.take(fit.chats).orEmpty()
            val first = chats.firstOrNull()
            val others = chats.drop(1)
            views.addView(
                R.id.lead,
                when {
                    news == null || first == null ->
                        message(context, if (shown == Shown.Outdated) "Open Zuse for the latest" else "Nothing running")
                    fit == Fit.Line -> row(context, first, news.asOf, now)
                    else -> lead(context, first, news, others.size, fit, now)
                },
            )
            views.setViewVisibility(R.id.chats, if (others.isEmpty()) View.GONE else View.VISIBLE)
            others.forEach { chat ->
                val row = row(context, chat, news?.asOf, now)
                row.setViewVisibility(R.id.state, View.GONE)
                row.setInt(R.id.row, "setBackgroundResource", R.drawable.widget_ruled)
                views.addView(R.id.chats, row)
            }
            views.setOnClickPendingIntent(R.id.widget, openChatIntent(context, first))
            return views
        }

        private fun message(context: Context, text: String): RemoteViews {
            val row = RemoteViews(context.packageName, R.layout.widget_progress_row)
            row.setImageViewResource(R.id.state, R.drawable.provider_zuse)
            row.color(context, R.id.state, "setColorFilter", R.color.widget_text)
            row.setTextViewText(R.id.title, text)
            row.setViewVisibility(R.id.time, View.GONE)
            row.setViewVisibility(R.id.detail, View.GONE)
            return row
        }

        /** The chat that matters most: its state above its title. */
        private fun lead(
            context: Context,
            chat: ProgressChat,
            news: Shown.Chats,
            others: Int,
            fit: Fit,
            now: Long,
        ): RemoteViews {
            val lead = RemoteViews(context.packageName, R.layout.widget_progress_lead)
            lead.chat(context, chat, news.asOf, now)
            lead.setTextViewText(R.id.status, chat.state.word)
            lead.color(context, R.id.status, "setTextColor", chat.state.color)
            if (chat.state != ProgressState.Working) lead.setViewVisibility(R.id.detail, View.GONE)
            val more = news.picture.running - news.picture.chats.take(others + 1).count { it.state.live }
            lead.setViewVisibility(R.id.more, if (more > 0) View.VISIBLE else View.GONE)
            lead.setTextViewText(R.id.more, "+$more more")
            // On its own it has the whole widget: the title sits at the foot, with room for a second line.
            val alone = others == 0
            lead.setInt(R.id.place, "setGravity", if (alone) Gravity.BOTTOM else Gravity.TOP)
            lead.setInt(R.id.title, "setMaxLines", if (alone && fit > Fit.Lead) 2 else 1)
            return lead
        }

        private fun row(context: Context, chat: ProgressChat, asOf: Long?, now: Long): RemoteViews {
            val row = RemoteViews(context.packageName, R.layout.widget_progress_row)
            row.chat(context, chat, asOf, now)
            row.setContentDescription(R.id.state, chat.state.text)
            row.color(context, R.id.detail, "setTextColor", chat.state.color)
            return row
        }

        /** What the first chat and the others have in common. */
        private fun RemoteViews.chat(context: Context, chat: ProgressChat, asOf: Long?, now: Long) {
            setTextViewText(R.id.title, chat.name)
            setImageViewResource(
                R.id.state,
                when (chat.state) {
                    ProgressState.Waiting -> R.drawable.progress_waiting
                    ProgressState.Working -> R.drawable.progress_working
                    ProgressState.Failed -> R.drawable.progress_failed
                    ProgressState.Done -> R.drawable.progress_done
                },
            )
            val counts = chat.state == ProgressState.Working && asOf == null
            setViewVisibility(R.id.time, if (counts) View.VISIBLE else View.GONE)
            setViewVisibility(R.id.detail, if (counts) View.GONE else View.VISIBLE)
            if (counts) setChronometer(R.id.time, SystemClock.elapsedRealtime() - (now - chat.since), null, true)
            else
                setTextViewText(
                    R.id.detail,
                    if (chat.state == ProgressState.Working)
                        "at " + DateFormat.getTimeFormat(context).format(Date(asOf ?: now))
                    else chat.state.word,
                )
            setOnClickPendingIntent(R.id.row, openChatIntent(context, chat))
        }

        /** What a person has to know, in a word or two. */
        private val ProgressState.word: String
            get() =
                when (this) {
                    ProgressState.Waiting -> "Needs you"
                    ProgressState.Failed -> "Failed"
                    ProgressState.Working -> "Working"
                    ProgressState.Done -> "Finished"
                }

        private val ProgressState.color: Int
            get() = if (this == ProgressState.Waiting) R.color.widget_waiting else R.color.widget_quiet
    }
}
