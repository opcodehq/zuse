@file:OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CompletableDeferred
import sh.zuse.core.AIConsentGate

/** Zuse's public pages, linked wherever the app asks for something. */
object ZusePages {
    val privacy: Uri = Uri.parse("https://www.zuse.sh/privacy")
    val terms: Uri = Uri.parse("https://www.zuse.sh/terms")
}

/**
 * Whether what you write may go to the AI service behind the agent you pick. Asked the first time
 * something would be sent, and changed any time under Privacy. Use from the main thread.
 */
object AIConsent {
    private var preferences: android.content.SharedPreferences? = null
    private var observed by mutableStateOf(false)
    /** The question on screen, answered by [answer]. */
    internal var question by mutableStateOf<CompletableDeferred<Boolean>?>(null)
        private set

    private val gate by lazy {
        AIConsentGate(
            preferences?.getBoolean(AIConsentGate.KEY, false) ?: false,
            persist = { value ->
                observed = value
                preferences?.edit()?.putBoolean(AIConsentGate.KEY, value)?.apply()
            },
            present = {
                val asking = CompletableDeferred<Boolean>()
                question = asking
                try {
                    asking.await()
                } finally {
                    if (question === asking) question = null
                }
            },
        )
    }

    fun init(context: Context) {
        preferences = context.getSharedPreferences("zuse-privacy", Context.MODE_PRIVATE)
        observed = gate.allowed
    }

    var allowed: Boolean
        get() = observed
        set(value) {
            gate.allowed = value
        }

    /** Asks unless already allowed. Two sends at once share one question. */
    suspend fun request(): Boolean = gate.request()

    /** [request], for callers that report why nothing was sent. */
    suspend fun require() = gate.require()

    /** Waiting messages ask once by themselves; a retry always asks. */
    suspend fun allowsFlush(retry: Boolean, queued: Boolean) = gate.allowsFlush(retry, queued)

    internal fun answer(value: Boolean) {
        question?.complete(value)
    }
}

private object AIConsentText {
    const val title = "Share with AI services?"
    const val what =
        "Your messages, the photos and files you attach, and the code and files the agent reads."
    const val who =
        "The AI company behind the agent you choose, such as Anthropic, OpenAI, Google, xAI or Cursor. Each has its own privacy policy."
    const val why = "So the agent can read your request and do the work."
    const val change = "You can change this any time in Settings, under Privacy."
}

/** Puts the question over whatever is on screen; only its two buttons close it. */
@Composable
fun AIConsentHost(openUri: (Uri) -> Unit) {
    if (AIConsent.question == null) return
    var answered by remember(AIConsent.question) { mutableStateOf(false) }
    val finish = { value: Boolean ->
        if (!answered) {
            answered = true
            AIConsent.answer(value)
        }
    }
    ModalBottomSheet(
        onDismissRequest = {},
        sheetMaxWidth = 560.dp,
        sheetState =
            rememberModalBottomSheetState(
                skipPartiallyExpanded = true,
                confirmValueChange = { it != SheetValue.Hidden },
            ),
        containerColor = MaterialTheme.colorScheme.surface,
        dragHandle = { SheetHandle() },
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = false),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding()) {
            Column(
                Modifier.weight(1f, fill = false)
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 24.dp)
                    .padding(top = 20.dp, bottom = 16.dp),
                verticalArrangement = Arrangement.spacedBy(20.dp),
            ) {
                Icon(Icons.Outlined.AutoAwesome, null, Modifier.size(30.dp))
                Text(
                    AIConsentText.title,
                    Modifier.semantics { heading() },
                    fontSize = 22.sp,
                    fontWeight = FontWeight.Bold,
                )
                ConsentPoint("What is shared", AIConsentText.what)
                ConsentPoint("Who gets it", AIConsentText.who)
                ConsentPoint("Why", AIConsentText.why)
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        AIConsentText.change,
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    Text(
                        "Privacy policy",
                        Modifier.clickable(role = Role.Button) { openUri(ZusePages.privacy) },
                        fontSize = 13.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textDecoration = TextDecoration.Underline,
                    )
                }
            }
            Column(
                Modifier.padding(horizontal = 24.dp).padding(top = 8.dp, bottom = 16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Button(
                    onClick = { finish(true) },
                    enabled = !answered,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp),
                    shape = CircleShape,
                    colors =
                        ButtonDefaults.buttonColors(
                            containerColor = brandFill,
                            contentColor = Color(0xFF17220B),
                        ),
                ) {
                    Text("Allow", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                }
                OutlinedButton(
                    onClick = { finish(false) },
                    enabled = !answered,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp),
                    shape = CircleShape,
                    border = BorderStroke(.5.dp, MaterialTheme.colorScheme.outline),
                    colors =
                        ButtonDefaults.outlinedButtonColors(
                            contentColor = MaterialTheme.colorScheme.onSurface
                        ),
                ) {
                    Text("Don’t allow", fontSize = 16.sp)
                }
            }
        }
    }
}

@Composable
private fun ConsentPoint(title: String, detail: String) {
    Column(
        Modifier.semantics(mergeDescendants = true) {},
        verticalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Text(title, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
        Text(detail, fontSize = 16.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/** What leaves the device, and Zuse's policies. */
@Composable
internal fun PrivacyPage(
    workspace: WorkspaceViewModel,
    openUri: (Uri) -> Unit,
    deleteAccount: () -> Unit,
) {
    Group {
        Row(
            Modifier.fillMaxWidth()
                .toggleable(AIConsent.allowed, role = Role.Switch) { AIConsent.allowed = it }
                .heightIn(min = 56.dp)
                .padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "Share with AI services",
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodyLarge,
            )
            Switch(
                checked = AIConsent.allowed,
                onCheckedChange = null,
                colors = SwitchDefaults.colors(checkedTrackColor = brandFill),
            )
        }
    }
    Text(
        "${AIConsentText.what} They go to the AI company behind the agent you choose. When this is off, Zuse asks before sending anything from this device. Chats already running on a computer keep going.",
        Modifier.padding(horizontal = 16.dp),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Group {
        NavRow(Icons.Outlined.PanTool, "Privacy policy", chevron = false) {
            openUri(ZusePages.privacy)
        }
        InsetDivider()
        NavRow(Icons.Outlined.Description, "Terms of service", chevron = false) {
            openUri(ZusePages.terms)
        }
    }
    if (workspace.signedIn)
        Group {
            NavRow(Icons.Outlined.Delete, "Delete account", destructive = true, onClick = deleteAccount)
        }
}

/** What deleting the account removes, and the button that does it. */
@Composable
internal fun DeleteAccountPage(workspace: WorkspaceViewModel) {
    var confirming by remember { mutableStateOf(false) }
    val deleting = workspace.deletingAccount
    Text(
        "This permanently deletes your Zuse account${workspace.account.email?.let { " ($it)" } ?: ""}. It can’t be undone.",
        Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
        style = MaterialTheme.typography.bodyLarge,
    )
    SectionHeader("What is deleted")
    Group {
        SettingsRow(Icons.Outlined.CloudQueue, "Cloud chats and computers", "Including code that hasn’t been pushed.", chevron = false)
        InsetDivider()
        SettingsRow(Icons.Outlined.CreditCard, "Your subscription", "Ends right away. Remaining time and credits are lost.", chevron = false)
        InsetDivider()
        SettingsRow(Icons.Outlined.AccountCircle, "Sign-in and connections", "Your account, linked computers, GitHub, Slack and other apps.", chevron = false)
    }
    SectionHeader("What stays")
    Group {
        SettingsRow(Icons.Outlined.Laptop, "Your own computers", "Projects and chats on them aren’t touched.", chevron = false)
        InsetDivider()
        SettingsRow(Icons.Outlined.ReceiptLong, "Payment records", "Receipts and usage, kept for tax.", chevron = false)
    }
    Button(
        onClick = { confirming = true },
        enabled = !deleting && workspace.signedIn,
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
        shape = androidx.compose.foundation.shape.RoundedCornerShape(12.dp),
        colors =
            ButtonDefaults.buttonColors(
                containerColor = MaterialTheme.colorScheme.errorContainer,
                contentColor = MaterialTheme.colorScheme.error,
            ),
    ) {
        Text(if (deleting) "Deleting…" else "Delete account")
    }
    workspace.accountDeletionFailure?.let {
        Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
    }
    if (confirming)
        AlertDialog(
            onDismissRequest = { confirming = false },
            title = { Text("Delete your account?") },
            text = { Text("Everything in it is deleted for good.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirming = false
                        workspace.deleteAccount()
                    }
                ) {
                    Text("Delete account", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = { TextButton(onClick = { confirming = false }) { Text("Cancel") } },
        )
}

/** Shown once the server accepted the deletion and the phone signed out. */
@Composable
internal fun AccountDeletedAlert(workspace: WorkspaceViewModel) {
    if (!workspace.accountDeleted) return
    AlertDialog(
        onDismissRequest = { workspace.accountDeleted = false },
        title = { Text("Your account is being deleted") },
        text = { Text("You’re signed out. Clearing your cloud computers can take a little while.") },
        confirmButton = { TextButton(onClick = { workspace.accountDeleted = false }) { Text("OK") } },
    )
}
