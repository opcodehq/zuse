@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)

package sh.zuse.android

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.ArrowForward
import androidx.compose.material.icons.automirrored.outlined.Comment
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Feedback
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.launch
import sh.zuse.core.*

/** The two views of one pull request, switched from the floating bar. */
private enum class PullRequestTab(val title: String) {
    Conversation("Conversation"),
    Files("Files"),
}

/**
 * One pull request: its summary, checks, activity and files, with comment and merge actions. As a
 * pane beside a chat ([embedded]) the chat owns the title bar.
 */
@Composable
internal fun PullRequestDetailScreen(
    store: PullRequestStore,
    link: PullRequestLink,
    onBack: (() -> Unit)? = null,
    embedded: Boolean = false,
) {
    val model = remember(link.url) { PullRequestDetailModel(link, store) }
    var tab by rememberSaveable { mutableStateOf(PullRequestTab.Conversation) }
    var showsMerge by remember { mutableStateOf(false) }
    var showsChecks by remember { mutableStateOf(false) }
    var notice by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(link.url, store.connectionKey) { if (store.available) model.load() }
    LaunchedEffect(link.url, store.connectionKey) { if (store.available) model.watch() }
    val detail = model.detail
    LaunchedEffect(tab, detail?.headRefOid, detail?.baseRefOid) {
        if (tab == PullRequestTab.Files) model.loadFiles()
    }
    Column(Modifier.fillMaxSize()) {
        if (!embedded) {
            var menu by remember { mutableStateOf(false) }
            Box(Modifier.fillMaxWidth().heightIn(min = 52.dp)) {
                if (onBack != null)
                    Box(Modifier.align(Alignment.CenterStart).padding(start = 4.dp)) {
                        SmallIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Back", onBack)
                    }
                Text(
                    link.shortLabel,
                    Modifier.align(Alignment.Center).padding(horizontal = 60.dp).semantics { heading() },
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Box(Modifier.align(Alignment.CenterEnd).padding(end = 4.dp)) {
                    SmallIcon(Icons.Outlined.MoreHoriz, "More", { menu = true })
                    ZuseMenu(menu, { menu = false }) {
                        PullRequestLinkMenu(link.url) { menu = false }
                        MenuDivider()
                        MenuItem("Refresh", Icons.Outlined.Refresh) {
                            menu = false
                            scope.launch { model.load(refresh = true) }
                        }
                    }
                }
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            val error = model.error
            when {
                !store.available && detail == null ->
                    PullRequestUnavailable(
                        "Not connected",
                        "Connect to your computer to see this pull request.",
                        Icons.Outlined.CloudOff,
                    )
                detail != null ->
                    PullRequestPage(
                        model,
                        detail,
                        tab,
                        notice,
                        onTab = { tab = it },
                        onMerge = { showsMerge = true },
                        onChecks = { showsChecks = true },
                    )
                error != null ->
                    PullRequestUnavailable("Couldn’t open this pull request", error, Icons.Outlined.ErrorOutline) {
                        scope.launch { model.load(refresh = true) }
                    }
                else -> PullRequestSkeleton()
            }
        }
    }
    if (showsMerge && detail != null)
        PullRequestMergeSheet(detail, onDismiss = { showsMerge = false }) { update, head ->
            val refusal = model.update(update, head)
            if (refusal == null && update is PullRequestUpdate.Merge) notice = "Merged into ${detail.baseRefName}."
            refusal
        }
    if (showsChecks && detail != null)
        ModalBottomSheet(
            onDismissRequest = { showsChecks = false },
            containerColor = MaterialTheme.colorScheme.background,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        ) {
            PullRequestChecksList(detail)
        }
}

@Composable
private fun PullRequestPage(
    model: PullRequestDetailModel,
    detail: PullRequestDetail,
    tab: PullRequestTab,
    notice: String?,
    onTab: (PullRequestTab) -> Unit,
    onMerge: () -> Unit,
    onChecks: () -> Unit,
) {
    var expandedSummary by rememberSaveable { mutableStateOf(false) }
    var showsCommits by rememberSaveable { mutableStateOf(true) }
    var barHeight by remember { mutableStateOf(120.dp) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    Box(Modifier.fillMaxSize()) {
        when (tab) {
            PullRequestTab.Conversation ->
                LazyColumn(
                    Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 6.dp, bottom = barHeight + 24.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    item("header") { PullRequestHeader(model, detail, notice) }
                    item("summary") {
                        Column(Modifier.padding(top = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Text("Summary", fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
                            PullRequestSummary(detail.body, expandedSummary) { expandedSummary = it }
                        }
                    }
                    item("checks") { PullRequestChecksRow(detail, onChecks) }
                    val items = PullRequestActivity.timeline(detail, showsCommits)
                    item("activity") {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Activity", Modifier.weight(1f), fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Box {
                                var menu by remember { mutableStateOf(false) }
                                SmallIcon(Icons.Outlined.FilterList, "Activity filter", { menu = true })
                                ZuseMenu(menu, { menu = false }) {
                                    MenuItem("Show commits", Icons.Outlined.Commit, selected = showsCommits) {
                                        menu = false
                                        showsCommits = !showsCommits
                                    }
                                }
                            }
                        }
                        if (detail.reviewThreads == null && detail.reviews.isNotEmpty())
                            Text(
                                "Inline review comments are loading…",
                                fontSize = 12.sp,
                                color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f),
                            )
                        if (items.isEmpty())
                            Text("No activity yet.", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                        }
                    }
                    items(items, key = { it.id }) { item ->
                        when (item) {
                            is PullRequestActivity.Comment -> PullRequestCommentCard(item.comment)
                            is PullRequestActivity.Review -> PullRequestReviewEvent(item.review)
                            is PullRequestActivity.Thread -> PullRequestThreadCard(item.thread)
                            is PullRequestActivity.Commit -> PullRequestCommitEvent(item.commit)
                        }
                    }
                }
            PullRequestTab.Files -> PullRequestFilesList(model, bottomPadding = barHeight + 24.dp)
        }
        Column(
            Modifier.align(Alignment.BottomCenter)
                .fillMaxWidth()
                .background(
                    Brush.verticalGradient(
                        listOf(
                            MaterialTheme.colorScheme.background.copy(alpha = 0f),
                            MaterialTheme.colorScheme.background.copy(alpha = .85f),
                            MaterialTheme.colorScheme.background.copy(alpha = .97f),
                        )
                    )
                )
                .onSizeChangedDp(density) { barHeight = it }
                .padding(horizontal = 14.dp, vertical = 8.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (tab == PullRequestTab.Conversation) PullRequestComposer(model)
            Row(verticalAlignment = Alignment.CenterVertically) {
                PullRequestTabs(tab, onTab)
                Spacer(Modifier.weight(1f))
                PullRequestMergeButton(detail, onMerge)
            }
        }
    }
}

private fun Modifier.onSizeChangedDp(density: androidx.compose.ui.unit.Density, change: (Dp) -> Unit) =
    onSizeChanged { with(density) { change(it.height.toDp()) } }

@Composable
private fun PullRequestHeader(model: PullRequestDetailModel, detail: PullRequestDetail, notice: String?) {
    Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
        androidx.compose.foundation.text.selection.SelectionContainer {
            Text(
                detail.title.ifEmpty { "Untitled pull request" },
                Modifier.semantics { heading() },
                fontSize = 24.sp,
                lineHeight = 30.sp,
                fontWeight = FontWeight.SemiBold,
            )
        }
        Row(
            Modifier.semantics(mergeDescendants = true) {},
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            PullRequestAvatar(detail.author, 20.dp)
            Text(detail.author.displayName, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
            Text(openedLine(model, detail), fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        PullRequestFacts(detail)
        if (notice != null) PullRequestNotice(notice, PullRequestTint.merged)
        model.watchError?.let { PullRequestNotice("Live updates paused: $it", MaterialTheme.colorScheme.onSurfaceVariant) }
    }
}

private fun openedLine(model: PullRequestDetailModel, detail: PullRequestDetail): String {
    val age = PullRequestAge.ago(model.createdAt)
    return when (detail.state) {
        PullRequestState.Merged -> "merged into ${detail.baseRefName}"
        PullRequestState.Closed -> "closed this"
        PullRequestState.Open -> if (age.isEmpty()) "opened this pull request" else "opened $age"
    }
}

@Composable
private fun PullRequestNotice(text: String, tint: Color) {
    Text(
        text,
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(tint.copy(alpha = .08f)).padding(horizontal = 12.dp, vertical = 8.dp),
        fontSize = 13.sp,
        color = tint,
    )
}

/** State, branches, size and reviewers in one compact card. */
@Composable
private fun PullRequestFacts(detail: PullRequestDetail) {
    PullRequestCard(padding = 12.dp) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            PullRequestChip {
                PullRequestGlyph(detail.state, detail.isDraft, 12.dp)
                Text(PullRequestStatusLabel.of(detail))
            }
            PullRequestChip {
                Icon(Icons.Outlined.AccountTree, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Text(detail.headRefName, Modifier.widthIn(max = 180.dp), maxLines = 1, overflow = TextOverflow.MiddleEllipsis)
                Icon(Icons.AutoMirrored.Outlined.ArrowForward, null, Modifier.size(11.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
                Text(detail.baseRefName, maxLines = 1)
            }
            PullRequestChip { PullRequestLineCounts(detail.additions, detail.deletions) }
            val reviewers = PullRequestReviewer.from(detail)
            PullRequestChip {
                if (reviewers.isEmpty()) {
                    Icon(Icons.Outlined.PersonOutline, null, Modifier.size(13.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    Text("No reviewers", color = MaterialTheme.colorScheme.onSurfaceVariant)
                } else {
                    Row(horizontalArrangement = Arrangement.spacedBy((-4).dp)) {
                        reviewers.take(4).forEach { reviewer ->
                            Box {
                                PullRequestAvatar(reviewer.actor, 18.dp)
                                val (icon, tint) =
                                    when (reviewer.verdict) {
                                        PullRequestReviewer.Verdict.Approved -> Icons.Filled.CheckCircle to PullRequestTint.open
                                        PullRequestReviewer.Verdict.ChangesRequested -> Icons.Filled.Error to PullRequestTint.deletion
                                        PullRequestReviewer.Verdict.Commented -> null to Color.Transparent
                                    }
                                if (icon != null)
                                    Icon(
                                        icon,
                                        null,
                                        Modifier.align(Alignment.BottomEnd).offset(3.dp, 3.dp).size(10.dp).clip(CircleShape).background(Color.White),
                                        tint = tint,
                                    )
                            }
                        }
                    }
                    Text(PullRequestReviewer.summary(reviewers), maxLines = 1)
                }
            }
            val method = detail.autoMergeMethod
            if (method != null)
                PullRequestChip {
                    Icon(Icons.Outlined.Update, null, Modifier.size(13.dp), tint = PullRequestTint.open)
                    Text("Auto-merge · ${(PullRequestMergeMethod.github(method) ?: PullRequestMergeMethod.Merge).shortName}")
                }
        }
    }
}

/** The description, folded to a few lines until asked for. */
@Composable
private fun PullRequestSummary(text: String, expanded: Boolean, onExpanded: (Boolean) -> Unit) {
    val trimmed = text.trim()
    if (trimmed.isEmpty()) {
        Text("No description provided.", fontSize = 16.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        return
    }
    var full by remember { mutableStateOf(0) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    val folded = with(density) { 168.dp.roundToPx() }
    val folds = full > folded + with(density) { 40.dp.roundToPx() }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Box(
            Modifier.animateContentSize()
                .then(if (folds && !expanded) Modifier.heightIn(max = 168.dp) else Modifier)
                .clipToBounds()
        ) {
            Box(Modifier.wrapContentHeight(unbounded = true, align = Alignment.Top).onSizeChanged { full = it.height }) {
                PullRequestMarkdownText(trimmed)
            }
            if (folds && !expanded)
                Box(
                    Modifier.align(Alignment.BottomCenter)
                        .fillMaxWidth()
                        .height(56.dp)
                        .background(Brush.verticalGradient(listOf(Color.Transparent, MaterialTheme.colorScheme.background)))
                )
        }
        if (folds)
            TextButton(onClick = { onExpanded(!expanded) }, contentPadding = PaddingValues(0.dp)) {
                Text(if (expanded) "Show less" else "Show more", fontSize = 15.sp, fontWeight = FontWeight.Medium)
                Icon(if (expanded) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore, null, Modifier.size(16.dp))
            }
    }
}

@Composable
private fun PullRequestChecksRow(detail: PullRequestDetail, onClick: () -> Unit) {
    val counts = PullRequestChecks.of(detail.checks)
    val ci = detail.effectiveCI.state
    val summary = PullRequestChecks.summary(detail)
    Row(
        Modifier.fillMaxWidth()
            .heightIn(min = 40.dp)
            .clickable(enabled = detail.checks.isNotEmpty(), role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) { contentDescription = "Checks, $summary" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text("Checks", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Icon(Icons.Outlined.ChevronRight, null, Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        Spacer(Modifier.weight(1f))
        PullRequestCheckIcon(
            when {
                counts.failed > 0 || ci == PullRequestCIState.Failed -> PullRequestCheckOutcome.Failed
                counts.pending > 0 || ci == PullRequestCIState.Pending -> PullRequestCheckOutcome.Pending
                else -> PullRequestCheckOutcome.Passed
            },
            muted =
                counts.total == 0 &&
                    ci !in setOf(PullRequestCIState.Passed, PullRequestCIState.Failed, PullRequestCIState.Pending),
        )
        Text(summary, fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun PullRequestTabs(tab: PullRequestTab, onTab: (PullRequestTab) -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(24.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(4.dp),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        PullRequestTab.entries.forEach { option ->
            val selected = option == tab
            Box(
                Modifier.size(50.dp, 40.dp)
                    .clip(CircleShape)
                    .background(if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .09f) else Color.Transparent)
                    .selectable(selected, role = Role.Tab) { onTab(option) }
                    .semantics { contentDescription = option.title },
                contentAlignment = Alignment.Center,
            ) {
                Icon(
                    if (option == PullRequestTab.Conversation) Icons.AutoMirrored.Outlined.Comment else Icons.Outlined.Difference,
                    null,
                    Modifier.size(18.dp),
                    tint = if (selected) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun PullRequestMergeButton(detail: PullRequestDetail, onClick: () -> Unit) {
    when (val gate = PullRequestMergeGate.of(detail)) {
        PullRequestMergeGate.Merged,
        PullRequestMergeGate.Closed ->
            Row(
                Modifier.height(48.dp).clip(RoundedCornerShape(24.dp)).background(MaterialTheme.colorScheme.surfaceContainerHigh).padding(horizontal = 18.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                PullRequestGlyph(detail.state, size = 14.dp)
                Text(
                    if (gate == PullRequestMergeGate.Merged) "Merged" else "Closed",
                    fontSize = 16.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = PullRequestTint.state(detail.state, false),
                )
            }
        else -> {
            val primary = gate.canMerge || gate == PullRequestMergeGate.Draft
            val hint = (gate as? PullRequestMergeGate.Blocked)?.let { "Can’t merge yet: ${it.blocker.label}" }
            Row(
                Modifier.height(48.dp)
                    .clip(RoundedCornerShape(24.dp))
                    .background(if (primary) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.surfaceContainerHigh)
                    .clickable(role = Role.Button, onClick = onClick)
                    .semantics { if (hint != null) stateDescription = hint }
                    .padding(horizontal = if (gate == PullRequestMergeGate.Draft) 18.dp else 22.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                val color = if (primary) MaterialTheme.colorScheme.onPrimary else MaterialTheme.colorScheme.onSurface
                Text(
                    if (gate == PullRequestMergeGate.Draft) "Ready for review" else "Merge",
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = color,
                    maxLines = 1,
                )
                Icon(Icons.Outlined.ExpandMore, null, Modifier.size(14.dp), tint = color.copy(alpha = .8f))
            }
        }
    }
}

@Composable
private fun PullRequestComposer(model: PullRequestDetailModel) {
    var draft by rememberSaveable(model.link.url) { mutableStateOf("") }
    var posting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var focused by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        error?.let { Text(it, Modifier.padding(horizontal = 6.dp), fontSize = 12.sp, color = PullRequestTint.deletion) }
        Row(
            Modifier.fillMaxWidth()
                .heightIn(min = 46.dp)
                .clip(RoundedCornerShape(23.dp))
                .background(MaterialTheme.colorScheme.surfaceContainerHigh),
            verticalAlignment = Alignment.Bottom,
        ) {
            androidx.compose.foundation.text.BasicTextField(
                draft,
                { draft = it },
                Modifier.weight(1f)
                    .padding(start = 16.dp, top = 13.dp, bottom = 13.dp, end = 6.dp)
                    .onFocusChangedCompat { focused = it }
                    .semantics { contentDescription = "Leave a comment" },
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = MaterialTheme.colorScheme.onSurface, fontSize = 16.sp),
                maxLines = if (focused) 6 else 1,
                cursorBrush = androidx.compose.ui.graphics.SolidColor(MaterialTheme.colorScheme.primary),
                decorationBox = { inner ->
                    if (draft.isEmpty())
                        Text("Leave a comment", fontSize = 16.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    inner()
                },
            )
            if (draft.isNotBlank() || posting)
                IconButton(
                    onClick = {
                        val body = draft
                        posting = true
                        error = null
                        scope.launch {
                            try {
                                model.comment(body)
                                // Keep anything typed while it was sending.
                                if (draft == body) draft = ""
                                focus.clearFocus()
                            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                                throw cancelled
                            } catch (failure: Exception) {
                                error = PullRequestErrorText.readable(failure)
                            } finally {
                                posting = false
                            }
                        }
                    },
                    enabled = !posting,
                    modifier = Modifier.padding(4.dp).size(38.dp),
                ) {
                    Box(
                        Modifier.size(34.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primary),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (posting) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = MaterialTheme.colorScheme.onPrimary)
                        else Icon(Icons.Outlined.ArrowUpward, "Post comment", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.onPrimary)
                    }
                }
        }
    }
}

private fun Modifier.onFocusChangedCompat(change: (Boolean) -> Unit) = onFocusChanged { change(it.isFocused) }

// Activity

@Composable
private fun PullRequestCommentHeader(actor: PullRequestActor, date: java.time.Instant?, detail: String? = null) {
    Row(
        Modifier.semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(7.dp),
    ) {
        PullRequestAvatar(actor, 20.dp)
        Text(actor.displayName, Modifier.weight(1f, fill = false), fontSize = 15.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (actor.isBot) PullRequestTag("bot", MaterialTheme.colorScheme.onSurfaceVariant)
        if (detail != null) Text(detail, fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Spacer(Modifier.weight(1f))
        Text(PullRequestAge.short(date), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
    }
}

@Composable
private fun CommentMenuBox(comment: PullRequestComment, content: @Composable () -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val clipboard = androidx.compose.ui.platform.LocalClipboardManager.current
    Box(Modifier.combinedClickableCompat { menu = true }) {
        content()
        ZuseMenu(menu, { menu = false }, alignEnd = false) {
            MenuItem("Copy text", Icons.Outlined.ContentCopy) {
                menu = false
                clipboard.setText(androidx.compose.ui.text.AnnotatedString(comment.body))
            }
            if (comment.url.startsWith("https://")) PullRequestLinkMenu(comment.url) { menu = false }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
private fun Modifier.combinedClickableCompat(onLongClick: () -> Unit) =
    combinedClickable(onClick = {}, onLongClick = onLongClick, indication = null, interactionSource = null)

@Composable
private fun PullRequestCommentCard(comment: PullRequestComment) {
    CommentMenuBox(comment) {
        PullRequestCard {
            PullRequestCommentHeader(comment.author, comment.date)
            if (comment.body.isBlank())
                Text("No description", fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            else PullRequestMarkdownText(comment.body)
        }
    }
}

/** "sam approved", with the review's summary below when it wrote one. */
@Composable
private fun PullRequestReviewEvent(review: PullRequestComment) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            Modifier.padding(horizontal = 4.dp).semantics(mergeDescendants = true) {},
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            val (icon, tint) =
                when (review.state.uppercase()) {
                    "APPROVED" -> Icons.Filled.CheckCircle to PullRequestTint.open
                    "CHANGES_REQUESTED" -> Icons.Filled.Feedback to PullRequestTint.deletion
                    else -> Icons.Outlined.Visibility to MaterialTheme.colorScheme.onSurfaceVariant
                }
            Icon(icon, null, Modifier.size(16.dp), tint = tint)
            Text(
                androidx.compose.ui.text.buildAnnotatedString {
                    pushStyle(androidx.compose.ui.text.SpanStyle(fontWeight = FontWeight.SemiBold, color = MaterialTheme.colorScheme.onSurface))
                    append(review.author.displayName)
                    pop()
                    append(" " + PullRequestActivity.reviewVerb(review.state))
                },
                Modifier.weight(1f),
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Text(PullRequestAge.short(review.date), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        }
        if (review.body.isNotBlank()) CommentMenuBox(review) { PullRequestCard { PullRequestMarkdownText(review.body) } }
    }
}

@Composable
private fun PullRequestCommitEvent(commit: PullRequestCommit) {
    Row(
        Modifier.padding(horizontal = 4.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(Icons.Outlined.Commit, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        Text(commit.authorName, fontSize = 14.sp, fontWeight = FontWeight.Medium, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
        Text(commit.shortOid, fontSize = 13.sp, fontFamily = FontFamily.Monospace, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
        Text(commit.messageHeadline, Modifier.weight(1f), fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text(PullRequestAge.short(commit.date), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
    }
}

/** An inline conversation: where it points, the code, then the comments in order. */
@Composable
private fun PullRequestThreadCard(thread: PullRequestReviewThread) {
    var expanded by rememberSaveable(thread.id) { mutableStateOf<Boolean?>(null) }
    val open = expanded ?: !thread.isResolved
    val location = buildList {
            add(thread.path)
            val line = thread.displayLine
            val start = thread.displayStartLine
            if (line != null) add(if (start != null && start != line) "Lines $start–$line" else "Line $line")
        }
        .joinToString(" · ")
    PullRequestCard(Modifier.animateContentSize()) {
        Row(
            Modifier.fillMaxWidth().clickable(role = Role.Button) { expanded = !open },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                location,
                Modifier.weight(1f),
                fontSize = 13.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 1,
                overflow = TextOverflow.StartEllipsis,
            )
            if (thread.isOutdated) PullRequestTag("Outdated", MaterialTheme.colorScheme.onSurfaceVariant)
            if (thread.isResolved) PullRequestTag("Resolved", PullRequestTint.open)
            Icon(if (open) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore, null, Modifier.size(16.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
        val root = thread.comments.firstOrNull() ?: return@PullRequestCard
        if (open) {
            val snippet = remember(root.diffHunk) { PullRequestHunkSnippet.lines(root.diffHunk) }
            if (snippet.isNotEmpty()) PullRequestSnippet(snippet)
            thread.comments.forEachIndexed { index, comment ->
                CommentMenuBox(comment) {
                    Row(Modifier.height(IntrinsicSize.Min)) {
                        if (index > 0) {
                            Box(Modifier.width(2.dp).fillMaxHeight().clip(CircleShape).background(MaterialTheme.colorScheme.onSurface.copy(alpha = .1f)))
                            Spacer(Modifier.width(10.dp))
                        }
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            PullRequestCommentHeader(comment.author, comment.date)
                            PullRequestMarkdownText(comment.body)
                        }
                    }
                }
            }
        } else
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                PullRequestAvatar(root.author, 16.dp)
                Text(
                    PullRequestMarkdown.firstLine(root.body),
                    Modifier.weight(1f),
                    fontSize = 14.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (thread.comments.size > 1)
                    Text("${thread.comments.size - 1} more", fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            }
    }
}

/** A few numbered diff lines, tinted, scrolling sideways for long lines. */
@Composable
private fun PullRequestSnippet(lines: List<DiffLine>) {
    PullRequestCodeBlock(
        lines,
        Modifier.clip(RoundedCornerShape(9.dp)).background(MaterialTheme.colorScheme.onSurface.copy(alpha = .03f)),
        markers = true,
    )
}

private fun lineTint(line: DiffLine): Color =
    when (line.kind) {
        DiffLine.Kind.ADDITION -> PullRequestTint.addition
        DiffLine.Kind.DELETION -> PullRequestTint.deletion
        else -> Color.Transparent
    }

/** Numbered lines on the left, monospaced code that scrolls sideways as one block. */
@Composable
internal fun PullRequestCodeBlock(lines: List<DiffLine>, modifier: Modifier = Modifier, markers: Boolean = false) {
    val digits = (lines.maxOfOrNull { it.newLine ?: it.oldLine ?: 0 } ?: 0).toString().length.coerceAtLeast(2)
    val rowHeight = 19.dp
    Row(
        modifier.fillMaxWidth().semantics(mergeDescendants = true) {
            contentDescription = "Code: " + lines.joinToString("\n") { it.text }
        }
    ) {
        Column {
            lines.forEach { line ->
                Box(
                    Modifier.height(rowHeight).background(lineTint(line).copy(alpha = .16f)).padding(start = 10.dp, end = 8.dp),
                    contentAlignment = Alignment.CenterEnd,
                ) {
                    Text(
                        (line.newLine ?: line.oldLine)?.toString().orEmpty(),
                        Modifier.width((digits * 7.5f + 4).dp),
                        fontSize = 11.sp,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = if (line.kind == DiffLine.Kind.CONTEXT) .7f else 1f),
                        textAlign = androidx.compose.ui.text.style.TextAlign.End,
                    )
                }
            }
        }
        BoxWithConstraints(Modifier.weight(1f)) {
            val minWidth = maxWidth
            Column(Modifier.horizontalScroll(rememberScrollState()).width(IntrinsicSize.Max).widthIn(min = minWidth)) {
                lines.forEach { line ->
                    val marker =
                        if (!markers) ""
                        else
                            when (line.kind) {
                                DiffLine.Kind.ADDITION -> "+ "
                                DiffLine.Kind.DELETION -> "− "
                                else -> "  "
                            }
                    Text(
                        (marker + line.text).ifEmpty { " " },
                        Modifier.fillMaxWidth().height(rowHeight).background(lineTint(line).copy(alpha = .1f)).padding(end = 16.dp),
                        fontSize = 12.5.sp,
                        lineHeight = 19.sp,
                        fontFamily = FontFamily.Monospace,
                        softWrap = false,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

// Checks

/** Every check on the pull request's head, failing first; each opens its run. */
@Composable
private fun PullRequestChecksList(detail: PullRequestDetail) {
    val checks = remember(detail.checks) { PullRequestChecks.ordered(detail.checks) }
    val counts = PullRequestChecks.of(detail.checks)
    val uri = androidx.compose.ui.platform.LocalUriHandler.current
    LazyColumn(Modifier.fillMaxWidth(), contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 32.dp)) {
        item {
            Row(
                Modifier.padding(horizontal = 4.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                PullRequestCheckIcon(
                    when {
                        counts.failed > 0 -> PullRequestCheckOutcome.Failed
                        counts.pending > 0 -> PullRequestCheckOutcome.Pending
                        else -> PullRequestCheckOutcome.Passed
                    },
                    28.dp,
                )
                Column {
                    Text(
                        when {
                            counts.failed == 1 -> "1 check failing"
                            counts.failed > 1 -> "${counts.failed} checks failing"
                            counts.pending > 0 -> "Checks running"
                            else -> "All checks passed"
                        },
                        Modifier.semantics { heading() },
                        fontSize = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Text(PullRequestChecks.summary(detail), fontSize = 15.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            if (counts.total < detail.ci.totalCount)
                Text(
                    "Some check details are unavailable.",
                    Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            Spacer(Modifier.height(12.dp))
        }
        itemsIndexed(checks, key = { index, check -> "$index:${check.id}" }) { index, check ->
            if (index > 0) HorizontalDivider(Modifier.padding(start = 50.dp), thickness = .5.dp, color = MaterialTheme.colorScheme.outlineVariant)
            val link = check.link
            Row(
                Modifier.fillMaxWidth()
                    .clickable(enabled = link != null) { link?.let { runCatching { uri.openUri(it) } } }
                    .padding(horizontal = 4.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(Modifier.width(24.dp), contentAlignment = Alignment.Center) { PullRequestCheckIcon(check.outcome, 18.dp) }
                Column(Modifier.weight(1f)) {
                    Text(check.title, fontSize = 16.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    val subtitle = buildList {
                        add(PullRequestChecks.label(check.outcome, check.rawStatus))
                        PullRequestChecks.duration(check)?.let(::add)
                        if (check.name.isNotEmpty() && check.context.isNotEmpty()) add(check.context)
                    }
                    Text(subtitle.joinToString(" · "), fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
                }
                if (link != null) Icon(Icons.Outlined.OpenInNew, "Open run", Modifier.size(14.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .6f))
            }
        }
    }
}
