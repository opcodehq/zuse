@file:OptIn(ExperimentalMaterial3Api::class)

package sh.zuse.android

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.automirrored.outlined.MergeType
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

/**
 * Merge options for one pull request: pick a method, confirm, and see GitHub's answer. When it can't
 * merge yet, says why and offers what can be done instead. [perform] sends an update against the
 * confirmed head and returns GitHub's reason when it declined.
 */
@Composable
internal fun PullRequestMergeSheet(
    detail: PullRequestDetail,
    onDismiss: () -> Unit,
    perform: suspend (PullRequestUpdate, String) -> String?,
) {
    var confirming by remember { mutableStateOf<PullRequestUpdate?>(null) }
    /** The head on screen when the confirmation opened: the only commit it may act on. */
    var confirmedHead by remember { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { !working })
    fun confirm(update: PullRequestUpdate) {
        failure = null
        confirming = update
        confirmedHead = detail.headRefOid
    }
    // New commits void a confirmation the user hasn't sent yet.
    LaunchedEffect(detail.headRefOid) {
        if (confirming != null && !working && confirmedHead != detail.headRefOid) {
            confirming = null
            failure = "New commits arrived. Review them before trying again."
        }
    }
    ModalBottomSheet(
        onDismissRequest = { if (!working) onDismiss() },
        sheetState = sheet,
        containerColor = MaterialTheme.colorScheme.background,
        dragHandle = null,
    ) {
        Column(Modifier.fillMaxWidth().animateContentSize().padding(bottom = 20.dp)) {
            Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 14.dp)) {
                IconButton(
                    onClick = {
                        if (confirming != null && !working) {
                            confirming = null
                            failure = null
                        } else if (!working) onDismiss()
                    },
                    enabled = !working,
                    modifier = Modifier.align(Alignment.CenterStart),
                ) {
                    Icon(
                        if (confirming == null) Icons.Outlined.Close else Icons.AutoMirrored.Outlined.ArrowBack,
                        if (confirming == null) "Close" else "Back",
                    )
                }
                val gate = PullRequestMergeGate.of(detail)
                Text(
                    when {
                        gate == PullRequestMergeGate.Draft -> "Draft"
                        gate == PullRequestMergeGate.Ready -> "Merge"
                        confirming == null -> "Can’t merge yet"
                        else -> "Merge"
                    },
                    Modifier.align(Alignment.Center),
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            Column(Modifier.padding(horizontal = 18.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                val update = confirming
                if (update != null)
                    Confirmation(detail, update, working) {
                        val head = confirmedHead ?: return@Confirmation
                        working = true
                        failure = null
                        scope.launch {
                            try {
                                val refusal = perform(update, head)
                                if (refusal != null) failure = refusal else onDismiss()
                            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                throw cancelled
                            } catch (error: Exception) {
                                // A lost reply may still mean GitHub applied it: never invite a blind retry.
                                failure =
                                    if (CommandOutcome.unknown(error))
                                        "Couldn’t confirm the change. It may already have gone through; refresh before trying again."
                                    else PullRequestErrorText.readable(error)
                            } finally {
                                working = false
                            }
                        }
                    }
                else Options(detail, ::confirm)
                failure?.let { message ->
                    Row(
                        Modifier.fillMaxWidth()
                            .clip(RoundedCornerShape(14.dp))
                            .background(PullRequestTint.deletion.copy(alpha = .08f))
                            .padding(12.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(Icons.Outlined.Warning, null, Modifier.size(18.dp), tint = PullRequestTint.deletion)
                        Text(message, fontSize = 14.sp, color = PullRequestTint.deletion)
                    }
                }
            }
        }
    }
}

@Composable
private fun Options(detail: PullRequestDetail, choose: (PullRequestUpdate) -> Unit) {
    val armed = PullRequestMergeMethod.github(detail.autoMergeMethod)
    when (val gate = PullRequestMergeGate.of(detail)) {
        PullRequestMergeGate.Ready -> {
            if (armed != null) AutoMergeArmed(armed) { choose(PullRequestUpdate.DisableAutoMerge) }
            MethodList { choose(PullRequestUpdate.Merge(it)) }
        }
        is PullRequestMergeGate.Blocked -> {
            Reason(gate.blocker.label, gate.blocker.explanation(detail.baseRefName), gate.blocker, detail)
            if (armed != null) AutoMergeArmed(armed) { choose(PullRequestUpdate.DisableAutoMerge) }
            else if (PullRequestMergeGate.offersAutoMerge(detail)) {
                Text(
                    "Merge automatically when ready",
                    Modifier.padding(horizontal = 4.dp),
                    fontSize = 13.sp,
                    fontWeight = FontWeight.Medium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                MethodList { choose(PullRequestUpdate.EnableAutoMerge(it)) }
            }
        }
        PullRequestMergeGate.Draft -> {
            Reason(
                "This pull request is a draft",
                "Mark it ready for review to ask for reviews and allow merging.",
                null,
                detail,
            )
            PrimaryButton("Ready for review") { choose(PullRequestUpdate.MarkReady) }
        }
        PullRequestMergeGate.Merged,
        PullRequestMergeGate.Closed ->
            Reason(
                if (gate == PullRequestMergeGate.Merged) "Already merged" else "Closed",
                if (gate == PullRequestMergeGate.Merged) "This pull request was merged into ${detail.baseRefName}."
                else "Reopen it on GitHub to merge it.",
                null,
                detail,
            )
    }
}

@Composable
private fun MethodList(choose: (PullRequestMergeMethod) -> Unit) {
    Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(MaterialTheme.colorScheme.surfaceContainer)) {
        PullRequestMergeMethod.entries.forEachIndexed { index, method ->
            if (index > 0) HorizontalDivider(Modifier.padding(start = 18.dp), thickness = .5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            Row(
                Modifier.fillMaxWidth().clickable(role = Role.Button) { choose(method) }.padding(horizontal = 18.dp, vertical = 13.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(method.title, fontSize = 17.sp, fontWeight = FontWeight.Medium)
                    Text(method.subtitle, fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                Icon(Icons.Outlined.ChevronRight, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            }
        }
    }
}

@Composable
private fun Reason(title: String, message: String, blocker: PullRequestBlocker?, detail: PullRequestDetail) {
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    val (icon: ImageVector, tint: Color) =
        when (blocker) {
            PullRequestBlocker.Conflicts -> Icons.AutoMirrored.Outlined.MergeType to PullRequestTint.deletion
            PullRequestBlocker.FailingChecks -> Icons.Outlined.Cancel to PullRequestTint.deletion
            PullRequestBlocker.ChangesRequested -> Icons.Outlined.Feedback to PullRequestTint.deletion
            PullRequestBlocker.PendingChecks -> Icons.Outlined.Schedule to PullRequestTint.attention
            PullRequestBlocker.UnknownStatus -> Icons.Outlined.HelpOutline to muted
            null ->
                if (detail.state == PullRequestState.Merged) Icons.AutoMirrored.Outlined.MergeType to PullRequestTint.merged
                else Icons.Outlined.EditNote to muted
        }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(MaterialTheme.colorScheme.surfaceContainer).padding(16.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(icon, null, Modifier.size(22.dp), tint = tint)
        Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(title, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            Text(message, fontSize = 14.sp, color = muted)
        }
    }
}

@Composable
private fun AutoMergeArmed(method: PullRequestMergeMethod, turnOff: () -> Unit) {
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(MaterialTheme.colorScheme.surfaceContainer).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Icon(Icons.Outlined.Update, null, Modifier.size(18.dp), tint = PullRequestTint.open)
            Text("Auto-merge is on (${method.shortName})", fontSize = 15.sp, fontWeight = FontWeight.Medium)
        }
        Text(
            "Turn off auto-merge",
            Modifier.clickable(role = Role.Button, onClick = turnOff),
            fontSize = 15.sp,
            fontWeight = FontWeight.Medium,
            color = MaterialTheme.colorScheme.error,
        )
    }
}

@Composable
private fun Confirmation(detail: PullRequestDetail, update: PullRequestUpdate, working: Boolean, run: () -> Unit) {
    val count = detail.commits?.size?.let { if (it == 1) "1 commit" else "$it commits" } ?: "Its commits"
    val (title, body, button) =
        when (update) {
            is PullRequestUpdate.Merge ->
                Triple(
                    "${update.method.title} #${detail.number}?",
                    when (update.method) {
                        PullRequestMergeMethod.Squash -> "$count will be combined into one commit on ${detail.baseRefName}."
                        PullRequestMergeMethod.Merge -> "$count will be added to ${detail.baseRefName} with a merge commit."
                        PullRequestMergeMethod.Rebase -> "$count will be replayed onto ${detail.baseRefName} one by one."
                    },
                    "Confirm ${update.method.title.lowercase()}",
                )
            is PullRequestUpdate.EnableAutoMerge ->
                Triple(
                    "Turn on auto-merge (${update.method.shortName})?",
                    "GitHub will merge this once its requirements pass.",
                    "Turn on auto-merge",
                )
            PullRequestUpdate.DisableAutoMerge ->
                Triple("Turn off auto-merge?", "This pull request will stay open until someone merges it.", "Turn off auto-merge")
            PullRequestUpdate.MarkReady ->
                Triple(
                    "Mark #${detail.number} ready for review?",
                    "Reviewers will be notified and the pull request can be merged.",
                    "Ready for review",
                )
        }
    Column(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(22.dp)).background(MaterialTheme.colorScheme.surfaceContainer).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(title, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Icon(Icons.Outlined.AccountTree, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            Text(detail.headRefName, Modifier.weight(1f, fill = false), fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
            Icon(Icons.AutoMirrored.Outlined.ArrowForward, null, Modifier.size(11.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            Text(detail.baseRefName, fontSize = 14.sp, maxLines = 1)
        }
        Text(body, fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    PrimaryButton(
        if (working) (if (update is PullRequestUpdate.Merge) "Merging…" else "Updating…") else button,
        busy = working,
        onClick = run,
    )
}

@Composable
private fun PrimaryButton(title: String, busy: Boolean = false, onClick: () -> Unit) {
    Button(
        onClick = onClick,
        enabled = !busy,
        modifier = Modifier.fillMaxWidth().height(52.dp),
        shape = RoundedCornerShape(26.dp),
    ) {
        if (busy) {
            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
            Spacer(Modifier.width(8.dp))
        }
        Text(title, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
    }
}
