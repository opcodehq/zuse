package sh.zuse.android

import android.content.ContentResolver
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.core.content.IntentCompat
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.withStarted
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import sh.zuse.core.ShareInbox
import sh.zuse.core.SharedText

/**
 * Where Android's share sheet hands things over. It copies them into the app, which only this
 * activity may read them for, then opens Zuse to ask which chat they are for.
 */
class ShareActivity : ComponentActivity() {
    private var problem by mutableStateOf<String?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val text =
            SharedText.compose(
                intent.getStringExtra(Intent.EXTRA_SUBJECT),
                intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString(),
            )
        val files = sharedFiles()
        if (text.isEmpty() && files.isEmpty()) {
            Toast.makeText(this, "There’s nothing here Zuse can take.", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        // A chat picked in the share sheet itself.
        val chat = intent.getStringExtra(Intent.EXTRA_SHORTCUT_ID)
        lifecycleScope.launch {
            try {
                val offers = withContext(Dispatchers.IO) { files.mapIndexed(::offer) }
                (application as ZuseApplication).shares.receive(text, offers, chat)
                withStarted { openZuse(chat) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                problem = failure.message ?: "What you shared couldn’t be saved. Share it again."
            }
        }
        setContent { ZuseTheme { SavingCard(files.size, problem, ::finish) } }
    }

    /** Only what another app grants: a path or Zuse's own files would hand out private data. */
    private fun sharedFiles(): List<Uri> {
        val many = IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
        val one = if (many == null) IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java) else null
        return (many ?: listOfNotNull(one)).filter {
            it.scheme == ContentResolver.SCHEME_CONTENT && it.authority?.startsWith(packageName) != true
        }
    }

    private fun offer(index: Int, uri: Uri): ShareInbox.Offer {
        val mime = contentResolver.getType(uri) ?: "application/octet-stream"
        val named =
            runCatching {
                    contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
                        if (it.moveToFirst()) it.getString(0) else null
                    }
                }
                .getOrNull()
                ?.takeIf { it.isNotBlank() }
        val kind = if (mime.startsWith("image/")) "Image" else "File"
        val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)?.let { ".$it" }.orEmpty()
        return ShareInbox.Offer(named ?: "$kind ${index + 1}$extension", mime) { contentResolver.openInputStream(uri) }
    }

    private fun openZuse(chat: String?) {
        startActivity(
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).apply {
                if (chat != null) setAction(Intent.ACTION_VIEW).setData(chatLink(chat))
            }
        )
        finish()
    }
}

/** Shown only when copying takes a moment, or failed. */
@Composable
private fun SavingCard(files: Int, problem: String?, onClose: () -> Unit) {
    var slow by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) {
        delay(400)
        slow = true
    }
    if (!slow && problem == null) return
    Box(Modifier.fillMaxSize().safeDrawingPadding().padding(16.dp), contentAlignment = Alignment.BottomCenter) {
        Surface(
            shape = RoundedCornerShape(24.dp),
            color = groupedBackground,
            contentColor = MaterialTheme.colorScheme.onSurface,
            shadowElevation = 8.dp,
            modifier = Modifier.widthIn(max = 480.dp).fillMaxWidth(),
        ) {
            Row(
                Modifier.padding(start = 20.dp, end = 8.dp, top = 12.dp, bottom = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                if (problem == null) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                Text(
                    problem ?: if (files == 1) "Adding a file to Zuse…" else "Adding $files files to Zuse…",
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.bodyLarge,
                )
                TextButton(onClose) { Text(if (problem == null) "Cancel" else "Close") }
            }
        }
    }
}
