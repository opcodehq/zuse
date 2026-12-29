package sh.zuse.android

import android.Manifest
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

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
private fun ProgressExample(names: Boolean, modifier: Modifier) {
    val quiet = MaterialTheme.colorScheme.onSurfaceVariant
    val type = MaterialTheme.typography
    Column(
        modifier
            .fillMaxWidth()
            .clearAndSetSemantics {}
            .clip(RoundedCornerShape(22.dp))
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .padding(start = 18.dp, top = 16.dp, end = 18.dp, bottom = 4.dp)
    ) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(painterResource(R.drawable.progress_waiting), null, Modifier.size(14.dp), tint = Color.Unspecified)
            Text("Needs you", Modifier.weight(1f), style = type.labelLarge, color = PullRequestTint.attention)
            Icon(painterResource(R.drawable.provider_zuse), null, Modifier.size(16.dp))
        }
        Text(
            if (names) "Move the settings page" else "Chat",
            Modifier.padding(top = 2.dp, bottom = 14.dp),
            style = type.titleLarge.copy(fontSize = 19.sp, fontWeight = FontWeight.SemiBold),
        )
        for ((title, time) in EXAMPLES) {
            HorizontalDivider(color = chromeFill)
            Row(Modifier.height(44.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(if (names) title else "Chat", Modifier.weight(1f), style = type.bodyMedium)
                Text(time, style = type.bodySmall.copy(fontFeatureSettings = "tnum"), color = quiet)
            }
        }
    }
}

private val EXAMPLES = listOf("Fix the login test" to "4:12", "Update the release notes" to "12:40")

@Composable
private fun About(text: String) =
    Text(
        text,
        Modifier.padding(horizontal = 16.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
