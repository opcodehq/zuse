package sh.zuse.android

import android.Manifest
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.util.SizeF
import android.widget.RemoteViews
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressPicture
import sh.zuse.core.ProgressRun
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressUpdate

/** Opens a chat, or Zuse when there is none to open. */
internal fun openChatIntent(context: Context, chat: ProgressChat?): PendingIntent {
    val intent = Intent(context, MainActivity::class.java).setAction(Intent.ACTION_VIEW)
    if (chat != null) intent.data = chatLink(chat.id, waits = chat.state == ProgressState.Waiting)
    return PendingIntent.getActivity(
        context,
        0,
        intent,
        PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
    )
}

/**
 * One silent notification for as long as chats run, a live update on Android 16, and an alert when
 * one needs the person or is done.
 */
object ProgressNotifications {
    private const val RUNNING = "progress"
    private const val NEEDS_YOU = "needs-you"
    private const val RESULTS = "results"
    private const val ID = 1
    private const val ALERT_ID = 2

    /** False when Android doesn't let Zuse notify. */
    fun show(context: Context, update: ProgressUpdate?, alert: Boolean): Boolean {
        val manager = NotificationManagerCompat.from(context)
        val now = System.currentTimeMillis()
        val shown = (update?.shown(now) as? ProgressUpdate.Shown.Chats)?.takeIf { it.asOf == null }
        val live = shown?.picture?.takeIf { it.live }
        val ignored = ProgressDismissed.preferences(context)
        if (live == null) {
            manager.cancel(ID)
            ignored.edit().clear().apply()
        }
        if (update == null) clearAlerts(context)
        // Alerts whose question was answered elsewhere.
        shown?.picture?.chats?.filter { it.state == ProgressState.Working }?.forEach { manager.cancel(it.id, ALERT_ID) }
        val allowed =
            Build.VERSION.SDK_INT < 33 ||
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
                    PackageManager.PERMISSION_GRANTED
        if (!allowed) return false
        channels(manager)
        if (live != null && !ignored.contains(ProgressDismissed.KEY))
            manager.notify(ID, running(context, live, update!!.at + ProgressUpdate.STALE_MS - now))
        val chat = shown?.picture?.chats?.firstOrNull { it.id == update?.buzz }
        if (alert && chat != null) manager.notify(chat.id, ALERT_ID, alert(context, chat))
        return true
    }

    fun clearAlerts(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.activeNotifications.filter { it.id == ALERT_ID }.forEach { manager.cancel(it.tag, it.id) }
    }

    private fun channels(manager: NotificationManagerCompat) =
        manager.createNotificationChannelsCompat(
            listOf(
                // Without a sound, but not of low importance: Android keeps those off the lock screen.
                NotificationChannelCompat.Builder(RUNNING, NotificationManagerCompat.IMPORTANCE_DEFAULT)
                    .setName("Running chats")
                    .setSound(null, null)
                    .setShowBadge(false)
                    .build(),
                NotificationChannelCompat.Builder(NEEDS_YOU, NotificationManagerCompat.IMPORTANCE_HIGH)
                    .setName("A chat needs you")
                    .build(),
                NotificationChannelCompat.Builder(RESULTS, NotificationManagerCompat.IMPORTANCE_DEFAULT)
                    .setName("A run finished")
                    .build(),
            )
        )

    private fun builder(context: Context, channel: String, title: String, text: String?) =
        NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.provider_zuse)
            .setColor(ContextCompat.getColor(context, R.color.widget_accent))
            .setContentTitle(title)
            .setContentText(text)

    internal fun running(context: Context, picture: ProgressPicture, lastsMs: Long): android.app.Notification {
        val first = picture.chats.firstOrNull()
        val single = first?.takeIf { picture.running == 1 }
        val lines =
            picture.chats.filter { it.state.live }.map { chat ->
                "${chat.name}: ${listOfNotNull(chat.count, chat.line).joinToString(", ")}"
            }
        val more = if (picture.more > 0) listOf("${picture.more} more") else emptyList()
        val title = single?.name ?: picture.summary
        val text = single?.line ?: lines.firstOrNull()
        val plan = single?.run?.takeIf { it.steps > 0 }
        return builder(context, RUNNING, title, text)
            .apply {
                when {
                    // Android 16 draws live updates itself, at the top of the lock screen.
                    Build.VERSION.SDK_INT < 36 ->
                        setStyle(NotificationCompat.DecoratedCustomViewStyle())
                            .setCustomBigContentView(drawn(context, picture))
                    plan != null -> setStyle(steps(plan))
                    single == null ->
                        setStyle(NotificationCompat.BigTextStyle().bigText((lines + more).joinToString("\n")))
                }
                if (plan != null) setSubText("${single.count} steps").setProgress(plan.steps, plan.done, false)
                if (single?.state == ProgressState.Working)
                    setWhen(single.run?.began ?: single.since).setUsesChronometer(true)
                else setShowWhen(false)
                if (plan != null || single?.state != ProgressState.Working) setShortCriticalText(chip(picture, plan))
            }
            // What the lock screen shows when it hides what is private.
            .setPublicVersion(builder(context, RUNNING, picture.summary, null).build())
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setOngoing(true)
            .setRequestPromotedOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(openChatIntent(context, first))
            .setDeleteIntent(ProgressDismissed.intent(context))
            .setTimeoutAfter(lastsMs)
            .build()
    }

    /** The same card as on the Home Screen. */
    private fun drawn(context: Context, picture: ProgressPicture): RemoteViews {
        // Android scales it to the width it gives a notification.
        val width = (context.resources.configuration.screenWidthDp - 64).coerceIn(240, 420).toFloat()
        val height = if (picture.chats.size == 1 && picture.more == 0) 138f else 16f + 50 * picture.chats.size
        return ProgressWidget.views(
            context,
            ProgressUpdate.Shown.Chats(picture, null),
            SizeF(width, height),
            System.currentTimeMillis(),
        )
    }

    /** A bar with a part for every step, as long as Android shows that many. */
    private fun steps(run: ProgressRun): NotificationCompat.ProgressStyle {
        val parts = if (run.steps > 10) listOf(run.steps) else List(run.steps) { 1 }
        return NotificationCompat.ProgressStyle()
            .setProgressSegments(
                parts.map { NotificationCompat.ProgressStyle.Segment(it).setColor(WidgetSheet.CITRON) }
            )
            .setProgress(run.done)
    }

    /** What fits in the status bar. */
    private fun chip(picture: ProgressPicture, plan: ProgressRun?) =
        when {
            picture.waiting > 0 -> "Needs you"
            plan != null -> "${plan.done}/${plan.steps}"
            else -> "${picture.working} chats"
        }

    internal fun alert(context: Context, chat: ProgressChat): android.app.Notification {
        val waits = chat.state == ProgressState.Waiting
        val channel = if (waits) NEEDS_YOU else RESULTS
        return builder(context, channel, chat.name, chat.state.text)
            .setPublicVersion(builder(context, channel, "Zuse", chat.state.text).build())
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPriority(if (waits) NotificationCompat.PRIORITY_HIGH else NotificationCompat.PRIORITY_DEFAULT)
            .setAutoCancel(true)
            .setContentIntent(openChatIntent(context, chat))
            .build()
    }
}

/** Someone who swiped the running chats away sees them again with the next run. */
class ProgressDismissed : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        preferences(context).edit().putBoolean(KEY, true).apply()
    }

    companion object {
        const val KEY = "dismissed"

        fun preferences(context: Context) =
            context.getSharedPreferences("zuse-progress-dismissed", Context.MODE_PRIVATE)

        fun intent(context: Context): PendingIntent =
            PendingIntent.getBroadcast(
                context,
                0,
                Intent(context, ProgressDismissed::class.java).setData(Uri.parse("zuse://progress")),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
    }
}
