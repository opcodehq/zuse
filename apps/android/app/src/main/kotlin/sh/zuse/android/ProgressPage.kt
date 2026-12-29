package sh.zuse.android

import android.Manifest
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.provider.Settings
import android.util.SizeF
import android.view.MotionEvent
import android.widget.FrameLayout
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import sh.zuse.core.ProgressUpdate.Shown

/** Asks Android once whether Zuse may notify, when there is first something to say. */
@Composable
internal fun ProgressPermission(progress: LiveProgress) {
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { progress.askedToNotify() }
    LaunchedEffect(progress.asksToNotify) {
        if (progress.asksToNotify && Build.VERSION.SDK_INT >= 33) ask.launch(Manifest.permission.POST_NOTIFICATIONS)
    }
}

/** Running chats outside the app: whether they show, with names or without. */
@Composable
internal fun ProgressPage(progress: LiveProgress, signedIn: Boolean) {
    val context = LocalContext.current
    val available = signedIn && progress.offered != false
    ProgressExample(progress.showsNames, Modifier.alpha(if (available && progress.on) 1f else .45f))
    Group {
        SwitchSetting("Show running chats", progress.on, available) { progress.turn(it) }
    }
    About(
        when {
            !signedIn -> "Sign in to see running chats in your notifications."
            progress.offered == false -> "Zuse Cloud can’t send live progress yet."
            else ->
                "On your lock screen and in the widget, while agents work. Connect a computer here once to include its chats."
        }
    )
    Group {
        SwitchSetting("Show chat names", progress.showsNames, available && progress.on) { progress.showNames(it) }
    }
    About(
        "Anyone who sees your lock screen can read them."
    )
    if (available && progress.on)
        Group {
            NavRow(ZuseIcons.Bell, "Sounds and alerts") {
                context.startActivity(
                    Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                )
            }
            val widgets = AppWidgetManager.getInstance(context)
            if (widgets?.isRequestPinAppWidgetSupported == true)
                NavRow(ZuseIcons.AddCircle, "Add widget to Home Screen", chevron = false) {
                    widgets.requestPinAppWidget(ComponentName(context, ProgressWidget::class.java), null, null)
                }
        }
}

/** What running chats look like outside Zuse, so the switches below show what they do. */
@Composable
private fun ProgressExample(names: Boolean, modifier: Modifier) =
    BoxWithConstraints(modifier.fillMaxWidth().clearAndSetSemantics {}) {
        val width = maxWidth.value
        AndroidView(
            { context ->
                // Only to look at: it opens nothing.
                object : FrameLayout(context) {
                    override fun onInterceptTouchEvent(event: MotionEvent) = true
                }
            },
            Modifier.fillMaxWidth().height(EXAMPLE.dp),
        ) { place ->
            val now = System.currentTimeMillis()
            val chats = WidgetSamples.chats(now).let { if (names) it else it.withoutNames() }
            place.removeAllViews()
            place.addView(
                ProgressWidget.views(place.context, Shown.Chats(chats, null), SizeF(width, EXAMPLE), now)
                    .apply(place.context, place)
            )
        }
    }

private const val EXAMPLE = 178f

@Composable
private fun About(text: String) =
    Text(
        text,
        Modifier.padding(horizontal = 16.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
