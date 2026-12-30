package sh.zuse.android

import android.appwidget.AppWidgetManager
import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import sh.zuse.core.AgentWidget

/** Picks which of the agents' widgets one on the Home Screen shows. Android opens it. */
class AgentWidgetPicker : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val place = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        val answer = Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, place)
        // Leaving without a choice doesn't add a new one.
        setResult(RESULT_CANCELED, answer)
        // Any app can open this, so only for a widget that is Zuse's.
        if (place !in AgentHomeWidget.places(this)) return finish()
        enableEdgeToEdge()
        val widgets = (application as ZuseApplication).homeWidgets
        var all by mutableStateOf<List<AgentWidget>?>(null)
        lifecycleScope.launch { all = widgets.shelf().all }
        setContent {
            ZuseTheme {
                Picker(all ?: return@ZuseTheme, ::finish) { widget ->
                    lifecycleScope.launch {
                        widgets.place(place, widget)
                        setResult(RESULT_OK, answer)
                        finish()
                    }
                }
            }
        }
    }
}

@androidx.compose.runtime.Composable
private fun Picker(widgets: List<AgentWidget>, onClose: () -> Unit, onPick: (AgentWidget) -> Unit) {
    LazyColumn(
        Modifier.fillMaxSize().background(groupedBackground).safeDrawingPadding().padding(horizontal = 16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        item {
            Row(Modifier.padding(vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "Pick a widget",
                    Modifier.weight(1f).semantics { heading() },
                    style = MaterialTheme.typography.titleLarge,
                    color = MaterialTheme.colorScheme.onSurface,
                )
                RoundIconButton(ZuseIcons.Close, "Close", onClose, size = 32.dp)
            }
        }
        if (widgets.isEmpty()) item { NoAgentWidgets() }
        items(widgets, key = { it.id }) { widget ->
            // The whole card picks it: its links work on the Home Screen.
            AgentWidgetTile(
                widget,
                Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).clickable(role = Role.Button) { onPick(widget) },
                openLink = null,
            )
        }
    }
}
