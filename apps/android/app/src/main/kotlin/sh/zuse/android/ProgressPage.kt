package sh.zuse.android

import android.Manifest
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp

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
    Group {
        SwitchSetting("Show running chats", progress.on, available) { progress.turn(it) }
    }
    About(
        when {
            !signedIn -> "Sign in to see running chats in your notifications."
            progress.offered == false -> "Zuse Cloud can’t send live progress yet."
            else ->
                "See what your agents are doing, for how long, and when they need you. It goes away when they are done. Chats on a computer show once that computer has been connected here."
        }
    )
    Group {
        SwitchSetting("Show chat names", progress.showsNames, available && progress.on) { progress.showNames(it) }
    }
    About(
        "Anyone who can see your lock screen can read them. Names of chats on your own computers are encrypted between that computer and this phone."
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
                NavRow(ZuseIcons.Widget, "Add the widget to your Home Screen", chevron = false) {
                    widgets.requestPinAppWidget(ComponentName(context, ProgressWidget::class.java), null, null)
                }
        }
}

@Composable
private fun About(text: String) =
    Text(
        text,
        Modifier.padding(horizontal = 16.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
