@file:OptIn(ExperimentalLayoutApi::class)

package sh.zuse.android

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.*
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleIn
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.*
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.*
import androidx.compose.ui.zIndex
import kotlin.math.abs
import kotlinx.coroutines.launch
import sh.zuse.core.*

private val LeadMode.icon
    get() =
        when (this) {
            LeadMode.Ask -> ZuseIcons.StatusQuestion
            LeadMode.Auto -> ZuseIcons.MagicStick3
            LeadMode.Off -> ZuseIcons.Moon
        }

/** "2 chats need you", or null with none waiting. */
private fun waitingLine(count: Int): String? = if (count == 0) null else if (count == 1) "1 chat needs you" else "$count chats need you"

/** The lead's row, above the chats it looks after. */
@Composable
internal fun LeadRow(workspace: WorkspaceViewModel, selected: Boolean = false, compact: Boolean = false, onOpen: (Intern) -> Unit) {
    val store = workspace.interns
    val lead = store.lead?.takeIf { store.leadMode != LeadMode.Off } ?: return
    val waiting = store.leadCases.size
    val detail = waitingLine(waiting) ?: "You're all caught up"
    val shape = RoundedCornerShape(if (compact) 10.dp else 18.dp)
    Row(
        Modifier.fillMaxWidth()
            .then(if (compact) Modifier else Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
            .clip(shape)
            .background(
                when {
                    !compact -> MaterialTheme.colorScheme.surfaceContainer
                    selected -> MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)
                    else -> Color.Transparent
                }
            )
            .then(if (compact) Modifier else Modifier.border(.5.dp, MaterialTheme.colorScheme.outlineVariant, shape))
            .clickable(role = Role.Button) { onOpen(lead) }
            .padding(horizontal = if (compact) 8.dp else 12.dp, vertical = if (compact) 6.dp else 10.dp)
            .semantics(mergeDescendants = true) { contentDescription = "Lead, $detail" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(if (compact) 10.dp else 12.dp),
    ) {
        InternTile(lead, if (compact) 28.dp else 40.dp)
        if (compact) Text("Lead", Modifier.weight(1f), fontSize = 15.sp)
        else
            Column(Modifier.weight(1f)) {
                Text("Lead", fontSize = 16.sp, fontWeight = FontWeight.Medium)
                Text(detail, fontSize = 14.sp, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        if (waiting > 0)
            Box(
                Modifier.heightIn(min = 24.dp).widthIn(min = 24.dp).clip(CircleShape).background(sendFill).padding(horizontal = 7.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text("$waiting", fontSize = 13.sp, fontWeight = FontWeight.SemiBold, color = Color.White)
            }
    }
}

/** The head of the lead's chat: who it is, and how it works, which a tap changes. */
@Composable
internal fun LeadHeader(workspace: WorkspaceViewModel, lead: Intern, leading: @Composable () -> Unit) {
    val store = workspace.interns
    val mode = store.leadMode ?: LeadMode.Off
    var menu by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 4.dp, end = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        leading()
        Box(Modifier.padding(start = 4.dp)) {
            Row(
                Modifier.clip(RoundedCornerShape(14.dp))
                    .clickable(role = Role.Button, onClickLabel = "Change how it works") { menu = true }
                    .padding(start = 6.dp, end = 12.dp, top = 5.dp, bottom = 5.dp)
                    .semantics(mergeDescendants = true) { heading() },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                InternTile(lead, 34.dp)
                Column {
                    Text("Lead", style = MaterialTheme.typography.titleMedium)
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(mode.label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        Icon(ZuseIcons.AltArrowDown, null, Modifier.size(11.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
            ZuseMenu(menu, { menu = false }, alignEnd = false, minWidth = 248.dp) {
                LeadMode.entries.forEach { option ->
                    MenuItem(option.label, option.icon, option.note, selected = option == mode, enabled = store.connected) {
                        if (option != mode) store.setLeadMode(option)
                    }
                }
            }
        }
    }
}

/**
 * What the lead's chat shows above the message box: the conversation once there is one, else who is
 * waiting, then the cards. [typing] says a card's reply has the keyboard, which needs the room.
 */
@Composable
internal fun LeadConversation(
    workspace: WorkspaceViewModel,
    lead: Intern,
    typing: Boolean,
    onReplying: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    transcript: @Composable (Modifier) -> Unit,
) {
    val store = workspace.interns
    val cases = store.leadCases
    // It asks with cards, so its chat has only begun once one of the two said something.
    val talked by remember {
        derivedStateOf {
            workspace.pending.isNotEmpty() ||
                workspace.sendingMessages.isNotEmpty() ||
                workspace.refusedMessages.isNotEmpty() ||
                workspace.shownMessages.any {
                    if (TranscriptTimeline.startsTurn(it)) !TranscriptTimeline.isHiddenUserMessage(it)
                    else TranscriptTimeline.isProse(it) && it.text.isNotBlank()
                }
        }
    }
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val tallest = if (talked && !typing) maxHeight * .8f else maxHeight
        Column(Modifier.fillMaxSize()) {
            if (talked) transcript(Modifier.weight(1f))
            else
                BoxWithConstraints(Modifier.weight(1f).fillMaxWidth(), contentAlignment = Alignment.Center) {
                    if (maxHeight >= 150.dp && (workspace.synced || cases.isNotEmpty())) LeadGreeting(lead, store.leadMode, cases.size)
                }
            if (cases.isNotEmpty())
                LeadDeck(workspace, cases, typing, tallest, onReplying)
        }
    }
    InternFailureAlert(store, Lead.INTERN_ID, "Couldn’t do that")
}

@Composable
private fun LeadGreeting(lead: Intern, mode: LeadMode?, waiting: Int) {
    val off = mode == LeadMode.Off
    Column(
        Modifier.padding(horizontal = 32.dp).semantics(mergeDescendants = true) {},
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        InternMascot(lead.avatar, 64.dp, resting = off)
        Text(
            waitingLine(waiting) ?: if (off) "Lead is off" else "You're all caught up",
            Modifier.padding(top = 16.dp),
            fontSize = 20.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
        )
        if (waiting == 0)
            Text(
                if (off) "Your chats wait for you, as usual." else "When a chat needs you, it shows up here.",
                Modifier.padding(top = 4.dp),
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
    }
}

/** One card at a time, with the next ones peeking out behind it. */
@Composable
private fun LeadDeck(
    workspace: WorkspaceViewModel,
    cases: List<LeadCase>,
    typing: Boolean,
    tallest: Dp,
    onReplying: (Boolean) -> Unit,
) {
    var picked by rememberSaveable { mutableStateOf<String?>(null) }
    val index = maxOf(0, cases.indexOfFirst { it.id == picked })
    val step = { by: Int -> picked = cases[(index + by + cases.size) % cases.size].id }
    val behind = minOf(2, cases.size - 1)
    val base = MaterialTheme.colorScheme.background
    val edge = MaterialTheme.colorScheme.outlineVariant
    val card = MaterialTheme.colorScheme.surfaceContainer
    Column(
        Modifier.fillMaxWidth()
            .heightIn(max = tallest)
            .then(if (typing) Modifier.imePadding() else Modifier)
            .verticalScroll(rememberScrollState())
            .padding(horizontal = 12.dp)
            .padding(top = 8.dp, bottom = if (typing) 10.dp else 8.dp)
    ) {
        Box {
            for (depth in behind downTo 1)
                Box(
                    Modifier.fillMaxWidth()
                        .padding(horizontal = 18.dp * depth)
                        .padding(top = 9.dp * (behind - depth))
                        .height(60.dp)
                        .clip(RoundedCornerShape(22.dp))
                        .background(card.copy(alpha = if (depth == 1) .7f else .45f).compositeOver(base))
                        .border(.5.dp, edge, RoundedCornerShape(22.dp))
                )
            AnimatedContent(
                cases[index],
                Modifier.padding(top = 9.dp * behind),
                transitionSpec = {
                    (fadeIn(tween(200)) + scaleIn(tween(280), .965f) + slideInVertically(tween(280)) { -it / 24 })
                        .togetherWith(fadeOut(tween(90)))
                },
                contentKey = { it.id },
                label = "card",
            ) { case ->
                LeadCard(
                    workspace,
                    case,
                    typing,
                    tallest,
                    pager =
                        if (cases.size < 2) null
                        else {
                            {
                                Text(
                                    "${index + 1} of ${cases.size}",
                                    fontSize = 13.sp,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                                JoinedButtons {
                                    CardStep(ZuseIcons.AltArrowLeft, "Previous chat", Joined.Start) { step(-1) }
                                    CardStep(ZuseIcons.AltArrowRight, "Next chat", Joined.End) { step(1) }
                                }
                            }
                        },
                    onReplying = {
                        // A card that leaves takes its own focus with it; it must not end the next one's.
                        if (it) picked = case.id
                        onReplying(it)
                    },
                )
            }
        }
    }
}

@Composable
private fun CardStep(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, joined: Joined, onClick: () -> Unit) {
    Box(
        Modifier.size(34.dp, 32.dp)
            .clip(joined.shape)
            .background(chromeFill)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, null, Modifier.size(15.dp), tint = MaterialTheme.colorScheme.onSurface.copy(alpha = .85f))
    }
}

/** What a card with pictures takes beside them. */
private val LeadWords = 336.dp

/** A stopped chat: what its agent needs, what it made, and the reply, which can be changed before it goes. */
@Composable
private fun LeadCard(
    workspace: WorkspaceViewModel,
    case: LeadCase,
    typing: Boolean,
    tallest: Dp,
    pager: (@Composable RowScope.() -> Unit)?,
    onReplying: (Boolean) -> Unit,
) {
    val store = workspace.interns
    val chat = store.chats[case.chatId]
    val project = workspace.projects.firstOrNull { it.id == chat?.spaceId }?.name?.takeIf { it.isNotBlank() }
    val stopped = CompactTime.label(case.stoppedAt).let { if (it == "now") "stopped just now" else "stopped $it ago" }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    var shown by rememberSaveable(case.id) { mutableIntStateOf(0) }
    /** With versions to choose from, the reply picks the one on top. */
    val suggestion = case.suggestion(shown)
    var text by remember(case.id) { mutableStateOf(TextFieldValue(store.leadDrafts[case.id].orEmpty())) }
    val write = { value: TextFieldValue ->
        text = value
        store.leadDrafts[case.id] = value.text
    }
    val field = remember { FocusRequester() }
    val focus = LocalFocusManager.current
    val offered = text.text.isEmpty() && suggestion.isNotEmpty()
    val reply = text.text.trim().ifEmpty { suggestion.trim() }
    val shape = RoundedCornerShape(24.dp)
    Column(
        Modifier.fillMaxWidth()
            .shadow(if (isZuseDarkTheme()) 0.dp else 6.dp, shape, ambientColor = Color.Black.copy(alpha = .3f), spotColor = Color.Black.copy(alpha = .3f))
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(.5.dp, MaterialTheme.colorScheme.outlineVariant, shape)
            .padding(16.dp)
            .semantics { paneTitle = case.title }
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(
                Modifier.weight(1f)
                    .clip(RoundedCornerShape(12.dp))
                    .clickable(role = Role.Button, onClickLabel = "Open this chat") { store.openChat(case.chatId, case.title) },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(11.dp),
            ) {
                Box(
                    Modifier.size(36.dp).clip(RoundedCornerShape(11.dp)).background(MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)),
                    contentAlignment = Alignment.Center,
                ) {
                    ProviderMark(chat?.harness.orEmpty(), 18.dp, model = chat?.model)
                }
                Column(Modifier.weight(1f)) {
                    Text(case.title, fontSize = 15.sp, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    Text(
                        listOfNotNull(project, stopped).joinToString(" · "),
                        fontSize = 12.5.sp,
                        lineHeight = 17.sp,
                        color = muted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            pager?.invoke(this)
        }
        if (case.images.isNotEmpty())
            LeadPictures(case.images, shown, small = typing, if (typing) 96.dp else (tallest - LeadWords).coerceIn(130.dp, 440.dp)) { next ->
                // The reply that picks the old one goes with it; the owner's own words stay.
                if (text.text == suggestion) write(TextFieldValue())
                shown = next
            }
        Text(case.ask, Modifier.padding(top = 12.dp, bottom = 14.dp), fontSize = 15.5.sp, lineHeight = 22.sp)
        val bubble = MaterialTheme.colorScheme.onSurface
        val ink = MaterialTheme.colorScheme.background
        val style = MaterialTheme.typography.bodyLarge.copy(fontSize = 15.5.sp, lineHeight = 22.sp, color = ink)
        BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
            BasicTextField(
                text,
                write,
                Modifier.widthIn(min = 72.dp, max = maxWidth * .9f)
                    .clip(RoundedCornerShape(18.dp, 18.dp, 6.dp, 18.dp))
                    .background(bubble)
                    .focusRequester(field)
                    .onFocusChanged { onReplying(it.isFocused) }
                    .semantics { contentDescription = "Your reply to ${case.title}" }
                    .padding(horizontal = 15.dp, vertical = 10.dp),
                textStyle = style,
                cursorBrush = SolidColor(ink),
                maxLines = 6,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                decorationBox = { inner ->
                    Box {
                        if (text.text.isEmpty())
                            Text(suggestion.ifEmpty { "What do you think?" }, style = style, color = ink.copy(alpha = .62f))
                        inner()
                    }
                },
            )
        }
        Row(Modifier.fillMaxWidth().padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) {
                if (offered)
                    Text(
                        "Edit this reply",
                        Modifier.offset(x = (-8).dp)
                            .clip(RoundedCornerShape(10.dp))
                            .clickable(role = Role.Button) {
                                write(TextFieldValue(suggestion, TextRange(suggestion.length)))
                                field.requestFocus()
                            }
                            .padding(horizontal = 8.dp, vertical = 12.dp),
                        fontSize = 13.sp,
                        color = muted,
                    )
            }
            JoinedButtons {
                JoinedButton("Skip", Joined.Start, {
                    focus.clearFocus()
                    store.skip(case)
                }, enabled = store.connected)
                JoinedButton(
                    "Send",
                    Joined.End,
                    {
                        focus.clearFocus()
                        store.answer(case, reply)
                    },
                    tone = ButtonTone.Primary,
                    enabled = reply.isNotEmpty() && store.connected,
                    icon = ZuseIcons.ArrowUp,
                )
            }
        }
    }
}

/**
 * What the chat's agent made: a pile with one on top and its neighbours peeking out at the sides. A
 * swipe brings the next one up, a tap opens the top one full size.
 */
@Composable
private fun LeadPictures(images: List<LeadImage>, shown: Int, small: Boolean, room: Dp, onPick: (Int) -> Unit) {
    val count = images.size
    val top = shown.coerceIn(0, count - 1)
    val tallest by animateDpAsState(room, label = "picture height")
    val scope = rememberCoroutineScope()
    val drag = remember { Animatable(0f) }
    val threshold = with(LocalDensity.current) { 48.dp.toPx() }
    /** Steps from the top one, going round, so both sides have a neighbour. */
    fun away(at: Int): Int {
        val half = (count - 1) / 2
        return Math.floorMod(at - top + half, count) - half
    }
    Column(Modifier.fillMaxWidth().padding(top = 14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        BoxWithConstraints(
            Modifier.fillMaxWidth()
                .draggable(
                    rememberDraggableState { delta -> scope.launch { drag.snapTo(drag.value + delta) } },
                    Orientation.Horizontal,
                    enabled = count > 1,
                    onDragStopped = { velocity ->
                        val go = drag.value + velocity * .12f
                        if (abs(go) > threshold) onPick(Math.floorMod(top + if (go < 0) 1 else -1, count))
                        drag.animateTo(0f, tween(260, easing = FastOutSlowInEasing))
                    },
                ),
            contentAlignment = Alignment.Center,
        ) {
            val widest = if (count > 1) maxWidth * .85f else maxWidth
            images.forEachIndexed { at, image ->
                key(image.path) {
                    val steps = away(at)
                    val place by animateFloatAsState(steps.toFloat(), tween(300, easing = FastOutSlowInEasing), label = "place")
                    LeadPicture(
                        image,
                        front = steps == 0,
                        widest,
                        tallest,
                        Modifier.zIndex(if (steps == 0) 1f else 0f).graphicsLayer {
                            val side = place.coerceIn(-1f, 1f)
                            translationX = side * size.width * .12f + if (steps == 0) drag.value else 0f
                            val scale = 1f - .1f * abs(side)
                            scaleX = scale
                            scaleY = scale
                            alpha = if (abs(steps) > 1) 0f else 1f
                        },
                    ) {
                        onPick(at)
                    }
                }
            }
        }
        if (count > 1 && !small)
            Row(
                Modifier.padding(top = 10.dp).horizontalScroll(rememberScrollState()).selectableGroup(),
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                images.forEachIndexed { at, image ->
                    val on = at == top
                    Text(
                        image.name,
                        Modifier.clip(CircleShape)
                            .background(if (on) MaterialTheme.colorScheme.onSurface.copy(alpha = .09f) else Color.Transparent)
                            .selectable(on, role = Role.Tab) { onPick(at) }
                            .padding(horizontal = 12.dp, vertical = 7.dp),
                        fontSize = 13.sp,
                        color = if (on) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                    )
                }
            }
    }
}

@Composable
private fun LeadPicture(image: LeadImage, front: Boolean, widest: Dp, tallest: Dp, modifier: Modifier, bringUp: () -> Unit) {
    val loaded = rememberPicture(ChatPicture(image.path, attached = true))
    var viewing by remember { mutableStateOf(false) }
    val bitmap = loaded.bitmap
    val shape = RoundedCornerShape(14.dp)
    // The ones behind step back into the shade.
    val shade by animateFloatAsState(if (front) 0f else if (isZuseDarkTheme()) .42f else .14f, label = "shade")
    Box(
        modifier
            .then(
                if (bitmap == null) Modifier.width(minOf(widest, 300.dp)).height(minOf(tallest, 200.dp))
                else {
                    val scale = minOf(widest / bitmap.width.dp, tallest / bitmap.height.dp)
                    Modifier.size(bitmap.width.dp * scale, bitmap.height.dp * scale)
                }
            )
            .shadow(if (front) 8.dp else 2.dp, shape)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainerHigh)
            .border(.5.dp, MaterialTheme.colorScheme.outlineVariant, shape)
            .clickable(role = Role.Button) { if (!front) bringUp() else if (bitmap != null) viewing = true else loaded.retry() }
            .semantics { contentDescription = if (front && bitmap != null) "Open ${image.name}" else "Show ${image.name}" },
        contentAlignment = Alignment.Center,
    ) {
        if (bitmap != null) Image(bitmap.asImageBitmap(), null, Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
        else if (loaded.error == null) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
        else
            Text(
                "This picture couldn't be loaded. Try again",
                Modifier.padding(20.dp),
                fontSize = 13.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
            )
        Box(Modifier.matchParentSize().alpha(shade).background(Color.Black))
    }
    if (viewing && bitmap != null) PictureViewer(bitmap, image.name) { viewing = false }
}

/** Settings → Experimental: the switch for the lead on the open computer. */
@Composable
internal fun ExperimentalPage(workspace: WorkspaceViewModel, onOpenLead: (Intern) -> Unit) {
    val store = workspace.interns
    var starting by remember { mutableStateOf(false) }
    val on = store.leadMode.let { it != null && it != LeadMode.Off }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    Text("Try features that are still in development.", style = MaterialTheme.typography.bodySmall, color = muted)
    Group {
        SwitchSetting("Lead", on, enabled = store.leadOffered && store.connected && !store.leadChanging) { next ->
            if (next) starting = true else store.setLeadMode(LeadMode.Off)
        }
        if (on) NavRow(ZuseIcons.ChatRoundLine, "Open Lead") { store.lead?.let(onOpenLead) }
    }
    Text(
        when {
            !store.connected -> "Connect to your computer to use Lead."
            !store.leadOffered -> "Update Zuse on ${workspace.sourceLabel} to use Lead."
            else -> "One chat that answers your other chats on ${workspace.sourceLabel} when they stop. It runs on your own model. Turning this off stops it."
        },
        Modifier.padding(horizontal = 4.dp),
        style = MaterialTheme.typography.bodySmall,
        color = muted,
    )
    if (starting)
        LeadStartSheet(store, onDismiss = { starting = false }) {
            starting = false
            onOpenLead(it)
        }
    else InternFailureAlert(store, Lead.INTERN_ID, "Couldn’t change Lead")
}

/** What the lead does and how it should work, before it starts. */
@Composable
private fun LeadStartSheet(store: InternStore, onDismiss: () -> Unit, onStarted: (Intern) -> Unit) {
    var mode by rememberSaveable { mutableStateOf(LeadMode.Ask) }
    val muted = MaterialTheme.colorScheme.onSurfaceVariant
    ZuseSheet("Lead", onDismiss, expand = true) {
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
            InternMascot(Lead.avatar, 84.dp)
            Text(
                "Never leave a chat waiting",
                Modifier.padding(top = 18.dp),
                fontSize = 24.sp,
                lineHeight = 30.sp,
                fontWeight = FontWeight.SemiBold,
                textAlign = TextAlign.Center,
            )
            Text(
                "When one of your chats stops and needs an answer, Lead writes the reply you would.",
                Modifier.widthIn(max = 340.dp).padding(top = 8.dp),
                fontSize = 15.sp,
                lineHeight = 21.sp,
                color = muted,
                textAlign = TextAlign.Center,
            )
            Row(Modifier.fillMaxWidth().padding(top = 26.dp).selectableGroup(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                listOf(LeadMode.Ask, LeadMode.Auto).forEach { option ->
                    val chosen = option == mode
                    val shape = RoundedCornerShape(18.dp)
                    Column(
                        Modifier.weight(1f)
                            .clip(shape)
                            .background(groupFill)
                            .border(if (chosen) 1.5.dp else .5.dp, if (chosen) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.outlineVariant, shape)
                            .selectable(chosen, role = Role.RadioButton) { mode = option }
                            .padding(16.dp)
                    ) {
                        Icon(option.icon, null, Modifier.size(19.dp), tint = if (chosen) MaterialTheme.colorScheme.onSurface else muted)
                        Text(option.label, Modifier.padding(top = 12.dp), fontSize = 15.sp, fontWeight = FontWeight.Medium)
                        Text(option.note, Modifier.padding(top = 1.dp), fontSize = 13.sp, lineHeight = 18.sp, color = muted)
                    }
                }
            }
            JoinedButton(
                "Start",
                Joined.Alone,
                { store.setLeadMode(mode, onStarted) },
                Modifier.fillMaxWidth().padding(top = 16.dp).heightIn(min = 48.dp),
                tone = ButtonTone.Primary,
                enabled = store.connected,
                busy = store.leadChanging,
            )
            Text(
                "Reads your recent replies to learn how you answer. Runs on your own model.",
                Modifier.padding(top = 12.dp),
                fontSize = 12.5.sp,
                lineHeight = 17.sp,
                color = muted,
                textAlign = TextAlign.Center,
                style = LocalTextStyle.current.copy(lineBreak = LineBreak.Heading),
            )
        }
        InternFailureAlert(store, Lead.INTERN_ID, "Couldn’t start Lead")
    }
}
