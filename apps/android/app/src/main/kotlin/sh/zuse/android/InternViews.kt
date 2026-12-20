@file:OptIn(ExperimentalMaterial3Api::class)

package sh.zuse.android

import android.graphics.BitmapFactory
import android.util.Base64
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.zIndex
import kotlinx.coroutines.launch
import sh.zuse.core.*

/** Colours the Intern screens share. */
object InternTint {
    val attention = Color(0xFFF08A24)
    val working = Color(0xFF34B35A)
    val progress = Color(0xFFE9B10E)
    val blocked = Color(0xFFE0453A)
    val done = Color(0xFF8E5BD8)
    val urgent = Color(0xFFE0453A)

    fun hex(value: Long): Color = Color(0xFF000000 or value)

    @Composable
    fun status(status: InternStatus): Color =
        when (status) {
            InternStatus.Active -> working
            InternStatus.Paused -> attention
            InternStatus.Stopped,
            InternStatus.Archived -> MaterialTheme.colorScheme.onSurfaceVariant
        }
}

private val mascotPaths = mutableMapOf<String, Path>()

/** A parsed outline; the art is a fixed, small set. */
private fun mascotPath(data: String): Path = mascotPaths.getOrPut(data) { PathParser().parsePathString(data).toPath() }

/** The 3D style's shading, as `Layer::shaded` in the Rust engine does it. */
private fun mascotLight(path: Path, color: Color): Brush {
    val box = path.getBounds()
    val shadow = InternTint.hex(0x12061f)
    return Brush.radialGradient(
        0f to lerp(color, Color.White, .62f),
        .2f to lerp(color, Color.White, .28f),
        .45f to color,
        1f to lerp(color, shadow, .45f),
        center = Offset(box.left + box.width * .35f, box.top + box.height * .27f),
        radius = (box.width + box.height) * .43f,
    )
}

/** The shared mascot, standing still. */
@Composable
fun InternMascot(avatar: InternAvatar, size: Dp = 28.dp, resting: Boolean = false) {
    val (mascot, color) = InternMascots.resolve(avatar)
    val solid = LocalNativeAppearance.current.mascots == "solid"
    Canvas(Modifier.size(size)) {
        val unit = this.size.width / InternMascots.SIDE
        val middle = this.size.width / 2
        withTransform({
            translate(middle, middle)
            scale(unit, unit, pivot = Offset.Zero)
        }) {
            for (layer in if (resting) mascot.resting else mascot.awake) {
                val path = mascotPath(layer.path)
                val fill = InternTint.hex(layer.color ?: color.body)
                if (layer.color == null && solid) drawPath(path, mascotLight(path, fill))
                else drawPath(path, fill, alpha = layer.alpha)
            }
        }
    }
}

private val pictureCache = mutableMapOf<String, ImageBitmap?>()

/** A small `data:image/…;base64,` picture, decoded once. */
private fun picture(url: String?): ImageBitmap? {
    if (url == null || !url.startsWith("data:image/")) return null
    return pictureCache.getOrPut(url) {
        runCatching {
            val bytes = Base64.decode(url.substringAfter(','), Base64.DEFAULT)
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size)?.asImageBitmap()
        }.getOrNull()
    }
}

/** An Intern's picture: its own image when it has one, otherwise its mascot. */
@Composable
fun InternAvatarView(intern: Intern, size: Dp = 28.dp) {
    val image = remember(intern.config.avatarImage) { picture(intern.config.avatarImage) }
    if (image != null)
        Image(
            image,
            null,
            Modifier.size(size).clip(RoundedCornerShape(size * .2f)),
            contentScale = ContentScale.Crop,
        )
    else InternMascot(intern.avatar, size, resting = intern.status != InternStatus.Active)
}

/** An Intern's face on a soft tile of its own colour, or its picture. */
@Composable
fun InternTile(intern: Intern, size: Dp = 40.dp) {
    val (_, color) = InternMascots.resolve(intern.avatar)
    val shape = RoundedCornerShape(size * .27f)
    Box(
        Modifier.size(size)
            .clip(shape)
            .background(InternTint.hex(color.body).copy(alpha = .16f))
            .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .06f), shape),
        contentAlignment = Alignment.Center,
    ) {
        if (intern.config.avatarImage != null && picture(intern.config.avatarImage) != null)
            InternAvatarView(intern, size)
        else InternMascot(intern.avatar, size * .72f, resting = intern.status != InternStatus.Active)
    }
}

/** A mascot on a soft tile of its colour, for faces that aren't a saved Intern yet. */
@Composable
fun InternFace(avatar: InternAvatar, size: Dp = 40.dp) {
    val (_, color) = InternMascots.resolve(avatar)
    val shape = RoundedCornerShape(size * .28f)
    Box(
        Modifier.size(size)
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .background(InternTint.hex(color.body).copy(alpha = .18f))
            .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .06f), shape),
        contentAlignment = Alignment.Center,
    ) {
        InternMascot(avatar, size * .72f)
    }
}

/** Three faces leaning together: the picture for having no Interns yet. */
@Composable
fun InternTrio(size: Dp = 64.dp) {
    val avatars = InternStarter.all.map { it.avatar }
    Row(horizontalArrangement = Arrangement.spacedBy(-size * .22f), verticalAlignment = Alignment.Bottom) {
        avatars.forEachIndexed { index, avatar ->
            val middle = index == 1
            Box(
                Modifier.zIndex(if (middle) 1f else 0f)
                    .offset(y = if (middle) -size * .08f else 0.dp)
                    .rotate(if (index == 0) -8f else if (index == 2) 8f else 0f)
            ) {
                InternFace(avatar, if (middle) size else size * .82f)
            }
        }
    }
}

/** The sidebar's Interns section with none yet: a small invitation in place of the list. */
@Composable
fun InternSidebarInvite(create: () -> Unit) {
    Surface(
        Modifier.fillMaxWidth().padding(horizontal = 4.dp, vertical = 4.dp),
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surfaceContainer,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = .5f)),
    ) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            InternTrio(34.dp)
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text("Create your first Intern", fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                Text(
                    "It looks after one goal and asks when it needs you.",
                    fontSize = 13.sp,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Button(onClick = create, modifier = Modifier.fillMaxWidth()) {
                Icon(Icons.Outlined.Add, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text("New Intern", fontWeight = FontWeight.SemiBold)
            }
        }
    }
}

/** An Intern's conversation with nothing in it yet: the Intern, waiting for its first message. */
@Composable
fun InternChatEmpty(intern: Intern, modifier: Modifier = Modifier) {
    Column(
        modifier.widthIn(max = 320.dp).padding(horizontal = 32.dp).semantics(mergeDescendants = true) {},
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        InternTile(intern, 76.dp)
        Text(
            "${intern.config.name} is ready",
            Modifier.padding(top = 18.dp),
            fontSize = 20.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
        )
        if (intern.config.purpose.isNotEmpty())
            Text(
                intern.config.purpose,
                Modifier.padding(top = 6.dp),
                fontSize = 15.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
        Text(
            "Tell it what to look at first.",
            Modifier.padding(top = 14.dp),
            fontSize = 13.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .7f),
            textAlign = TextAlign.Center,
        )
    }
}

/** A thread's status in the same small slot everywhere it is listed. */
@Composable
fun InternThreadMark(rank: InternThreadRank) {
    Box(Modifier.size(16.dp).semantics { contentDescription = rank.label }, contentAlignment = Alignment.Center) {
        when (rank) {
            InternThreadRank.Working -> CircularProgressIndicator(Modifier.size(12.dp), strokeWidth = 1.5.dp)
            InternThreadRank.NeedsYou -> Box(Modifier.size(7.dp).clip(CircleShape).background(InternTint.attention))
            InternThreadRank.Queued ->
                Icon(Icons.Outlined.Schedule, null, Modifier.size(12.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
            InternThreadRank.Idle ->
                Box(
                    Modifier.size(8.dp)
                        .border(1.2.dp, MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .5f), CircleShape)
                )
        }
    }
}

/** The count of things waiting on the user, in the app's warning colour. */
@Composable
fun InternNeedsYouBadge(count: Int) {
    Box(
        Modifier.heightIn(min = 20.dp)
            .widthIn(min = 20.dp)
            .clip(CircleShape)
            .background(InternTint.attention)
            .padding(horizontal = 6.dp)
            .semantics {
                contentDescription = if (count == 1) "1 thing waiting for you" else "$count things waiting for you"
            },
        contentAlignment = Alignment.Center,
    ) {
        Text("$count", fontSize = 12.sp, fontWeight = FontWeight.SemiBold, color = Color.White)
    }
}

/** An issue's status as a small drawn mark, distinct per status like a tracker's. */
@Composable
fun IssueStatusIcon(status: InternIssueStatus, size: Dp = 16.dp) {
    val secondary = MaterialTheme.colorScheme.onSurfaceVariant
    Canvas(Modifier.size(size).semantics { contentDescription = status.label }) {
        val s = this.size.minDimension
        val line = maxOf(1.3f * density, s * .09f)
        val radius = s / 2 - line / 2
        when (status) {
            InternIssueStatus.Backlog ->
                drawCircle(
                    secondary,
                    radius,
                    style = Stroke(line, pathEffect = PathEffect.dashPathEffect(floatArrayOf(s * .13f, s * .12f))),
                )
            InternIssueStatus.Todo -> drawCircle(secondary, radius, style = Stroke(line))
            InternIssueStatus.InProgress,
            InternIssueStatus.InReview -> {
                val tint = if (status == InternIssueStatus.InProgress) InternTint.progress else InternTint.working
                drawCircle(tint, radius, style = Stroke(line))
                val inset = line * 2
                drawArc(
                    tint,
                    -90f,
                    360f * (if (status == InternIssueStatus.InProgress) .5f else .75f),
                    useCenter = true,
                    topLeft = Offset(inset, inset),
                    size = Size(s - inset * 2, s - inset * 2),
                )
            }
            else -> {
                val fill =
                    when (status) {
                        InternIssueStatus.NeedsYou -> InternTint.attention
                        InternIssueStatus.Blocked -> InternTint.blocked
                        InternIssueStatus.Done -> InternTint.done
                        else -> secondary.copy(alpha = .7f)
                    }
                drawCircle(fill, s / 2)
                val w = Stroke(s * .12f, cap = androidx.compose.ui.graphics.StrokeCap.Round)
                val c = s / 2
                val k = s * .2f
                when (status) {
                    InternIssueStatus.NeedsYou -> {
                        drawLine(Color.White, Offset(c, c - k * 1.1f), Offset(c, c + k * .25f), w.width, w.cap)
                        drawCircle(Color.White, w.width * .6f, Offset(c, c + k * 1f))
                    }
                    InternIssueStatus.Blocked -> drawLine(Color.White, Offset(c - k, c), Offset(c + k, c), w.width, w.cap)
                    InternIssueStatus.Done -> {
                        drawLine(Color.White, Offset(c - k, c), Offset(c - k * .25f, c + k * .8f), w.width, w.cap)
                        drawLine(Color.White, Offset(c - k * .25f, c + k * .8f), Offset(c + k * 1.1f, c - k * .8f), w.width, w.cap)
                    }
                    else -> {
                        drawLine(Color.White, Offset(c - k * .8f, c - k * .8f), Offset(c + k * .8f, c + k * .8f), w.width, w.cap)
                        drawLine(Color.White, Offset(c + k * .8f, c - k * .8f), Offset(c - k * .8f, c + k * .8f), w.width, w.cap)
                    }
                }
            }
        }
    }
}

/** Priority as signal bars; urgent is a filled warning tile. */
@Composable
fun IssuePriorityIcon(priority: InternIssuePriority, size: Dp = 14.dp) {
    val ink = MaterialTheme.colorScheme.onSurface
    Canvas(Modifier.size(size).semantics { contentDescription = priority.label + " priority" }) {
        val s = this.size.minDimension
        if (priority == InternIssuePriority.Urgent) {
            drawRoundRect(InternTint.urgent, cornerRadius = androidx.compose.ui.geometry.CornerRadius(s * .22f))
            drawLine(Color.White, Offset(s / 2, s * .22f), Offset(s / 2, s * .58f), s * .14f)
            drawCircle(Color.White, s * .08f, Offset(s / 2, s * .76f))
        } else {
            val filled =
                when (priority) {
                    InternIssuePriority.High -> 3
                    InternIssuePriority.Normal -> 2
                    else -> 1
                }
            val width = s * .22f
            val gap = s * .12f
            val start = (s - (width * 3 + gap * 2)) / 2
            for (bar in 0 until 3) {
                val height = s * (.42f + .26f * bar)
                drawRoundRect(
                    ink.copy(alpha = if (bar < filled) .62f else .16f),
                    topLeft = Offset(start + bar * (width + gap), s - height),
                    size = Size(width, height),
                    cornerRadius = androidx.compose.ui.geometry.CornerRadius(s * .08f),
                )
            }
        }
    }
}

/** Who holds an issue: you, the Intern (its mascot) or one of its threads. */
@Composable
fun IssueOwnerMark(owner: InternIssueOwner?, intern: Intern?, workspace: WorkspaceViewModel, size: Dp = 18.dp) {
    Box(Modifier.size(size), contentAlignment = Alignment.Center) {
        when {
            owner == InternIssueOwner.User -> AccountAvatar(workspace, size)
            owner != null && intern != null -> InternAvatarView(intern, size)
            else -> {
                val tint = MaterialTheme.colorScheme.onSurfaceVariant
                Canvas(Modifier.fillMaxSize()) {
                    drawCircle(
                        tint.copy(alpha = .6f),
                        this.size.minDimension / 2 - density / 2,
                        style = Stroke(density, pathEffect = PathEffect.dashPathEffect(floatArrayOf(2 * density, 2 * density))),
                    )
                }
                Icon(Icons.Outlined.Person, "No owner", Modifier.size(size * .55f), tint = tint)
            }
        }
    }
}

/** A harness id as people say it: `claude-code` is "Claude Code". */
fun internHarnessName(id: String): String =
    when (id.lowercase()) {
        "claude-code",
        "claude" -> "Claude Code"
        "codex" -> "Codex"
        "opencode" -> "OpenCode"
        "oh-my-pi" -> "Oh My Pi"
        else -> id.split("-").joinToString(" ") { it.replaceFirstChar(Char::uppercaseChar) }
    }

/** A ready-made goal for a first Intern: a name, what it looks after and a face. */
data class InternStarter(val name: String, val purpose: String, val avatar: InternAvatar) {
    companion object {
        val all =
            listOf(
                InternStarter(
                    "Release lead",
                    "Keep main green, land pull requests that are ready and ship a release when it’s time.",
                    InternAvatar("bolt", "green"),
                ),
                InternStarter(
                    "Bug triager",
                    "Sort new issues, reproduce the clear ones and fix the small ones.",
                    InternAvatar("ace", "coral"),
                ),
                InternStarter(
                    "Docs gardener",
                    "Keep the docs in step with the code and fix whatever drifts.",
                    InternAvatar("squire", "violet"),
                ),
            )
    }
}

/** Every face and colour an Intern can wear, as two rows of small swatches. */
@Composable
fun InternLookPicker(avatar: InternAvatar, onChange: (InternAvatar) -> Unit) {
    val (mascot, color) = InternMascots.resolve(avatar)
    Column(verticalArrangement = Arrangement.spacedBy(14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Row(
            Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            InternMascots.mascots.forEach { option ->
                val selected = option.id == mascot.id
                val shape = RoundedCornerShape(13.dp)
                Box(
                    Modifier.size(46.dp)
                        .clip(shape)
                        .background(InternTint.hex(color.body).copy(alpha = if (selected) .22f else .08f))
                        .border(2.dp, if (selected) MaterialTheme.colorScheme.primary else Color.Transparent, shape)
                        .clickable { onChange(InternAvatar(option.id, color.id)) }
                        .semantics {
                            contentDescription = option.name
                            this.selected = selected
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    InternMascot(InternAvatar(option.id, color.id), 30.dp)
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            InternMascots.colors.forEach { option ->
                val selected = option.id == color.id
                Box(
                    Modifier.size(34.dp)
                        .clip(CircleShape)
                        .border(
                            2.dp,
                            if (selected) MaterialTheme.colorScheme.onSurface.copy(alpha = .7f) else Color.Transparent,
                            CircleShape,
                        )
                        .clickable { onChange(InternAvatar(mascot.id, option.id)) }
                        .semantics {
                            contentDescription = option.id.replaceFirstChar(Char::uppercaseChar)
                            this.selected = selected
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(24.dp).clip(CircleShape).background(InternTint.hex(option.body)))
                }
            }
        }
    }
}

/** A pushed page's header: back, the title, and its own actions. */
@Composable
fun InternPageHeader(title: String, onBack: (() -> Unit)?, actions: @Composable () -> Unit = {}) {
    Box(Modifier.fillMaxWidth().heightIn(min = 52.dp)) {
        if (onBack != null)
            Box(Modifier.align(Alignment.CenterStart).padding(start = 4.dp)) {
                SmallIcon(Icons.AutoMirrored.Outlined.ArrowBack, "Back", onBack)
            }
        Text(
            title,
            Modifier.align(Alignment.Center).padding(horizontal = 60.dp).semantics { heading() },
            fontSize = 17.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Box(Modifier.align(Alignment.CenterEnd).padding(end = 4.dp)) { actions() }
    }
}

/** A grouped card of rows, as on the settings pages. */
@Composable
fun InternGroup(
    title: String? = null,
    titleColor: Color = MaterialTheme.colorScheme.onSurfaceVariant,
    trailing: (@Composable () -> Unit)? = null,
    footer: String? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (title != null || trailing != null)
            Row(Modifier.padding(start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(title.orEmpty(), Modifier.weight(1f), fontSize = 13.sp, color = titleColor)
                trailing?.invoke()
            }
        Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainer) {
            Column(content = content)
        }
        if (footer != null)
            Text(
                footer,
                Modifier.padding(horizontal = 16.dp),
                fontSize = 13.sp,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
    }
}

@Composable
fun InternDivider(start: Dp = 16.dp) {
    HorizontalDivider(
        Modifier.padding(start = start),
        thickness = .5.dp,
        color = MaterialTheme.colorScheme.outlineVariant,
    )
}

/** A centred empty state with an optional action. */
@Composable
fun InternEmpty(icon: androidx.compose.ui.graphics.vector.ImageVector, title: String, detail: String) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 20.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(icon, null, Modifier.size(26.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .55f))
        Text(title, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        Text(
            detail,
            fontSize = 15.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
    }
}

/** A single text answer: decisions, thread messages and issue replies. */
@Composable
fun InternAnswerSheet(
    title: String,
    prompt: String,
    placeholder: String,
    action: String,
    footnote: String? = null,
    initial: String = "",
    monospace: Boolean = false,
    onDismiss: () -> Unit,
    submit: suspend (String) -> Boolean,
) {
    var text by remember { mutableStateOf(initial) }
    var sending by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true, confirmValueChange = { !sending })
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    ModalBottomSheet(onDismissRequest = { if (!sending) onDismiss() }, sheetState = sheet) {
        Column(
            Modifier.fillMaxWidth().imePadding().padding(horizontal = 20.dp).padding(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onDismiss, enabled = !sending) { Text("Cancel") }
                Text(
                    title,
                    Modifier.weight(1f),
                    fontSize = 17.sp,
                    fontWeight = FontWeight.SemiBold,
                    textAlign = TextAlign.Center,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                val ready = !sending && text.isNotBlank() && text != initial
                TextButton(
                    onClick = {
                        sending = true
                        scope.launch {
                            val sent = submit(if (monospace) text else text.trim())
                            sending = false
                            if (sent) onDismiss()
                        }
                    },
                    enabled = ready,
                ) {
                    if (sending) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
                    else Text(action, fontWeight = FontWeight.SemiBold)
                }
            }
            if (prompt.isNotBlank())
                Surface(shape = RoundedCornerShape(12.dp), color = MaterialTheme.colorScheme.surfaceContainerHigh) {
                    androidx.compose.foundation.text.selection.SelectionContainer {
                        Text(prompt, Modifier.fillMaxWidth().padding(14.dp), fontSize = 15.sp)
                    }
                }
            OutlinedTextField(
                text,
                { text = it },
                Modifier.fillMaxWidth().heightIn(min = if (monospace) 280.dp else 110.dp).focusRequester(focus),
                placeholder = { Text(placeholder) },
                textStyle =
                    if (monospace) MaterialTheme.typography.bodyMedium.copy(fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace)
                    else MaterialTheme.typography.bodyLarge,
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
            )
            if (footnote != null)
                Text(footnote, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

/** One option in a choice sheet. */
data class ChoiceOption<T>(
    val value: T,
    val title: String,
    val subtitle: String? = null,
    val icon: (@Composable () -> Unit)? = null,
)

/** A small sheet with one list of options and a check on the current ones. */
@Composable
fun <T> ChoiceSheet(
    title: String,
    options: List<ChoiceOption<T>>,
    selected: (T) -> Boolean,
    onDismiss: () -> Unit,
    closesOnChoice: Boolean = true,
    footer: (@Composable () -> Unit)? = null,
    choose: (T) -> Unit,
) {
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Text(
            title,
            Modifier.fillMaxWidth().padding(bottom = 8.dp).semantics { heading() },
            fontSize = 17.sp,
            fontWeight = FontWeight.SemiBold,
            textAlign = TextAlign.Center,
        )
        LazyColumn(Modifier.fillMaxWidth().padding(bottom = 16.dp)) {
            items(options, key = { it.title + it.value.hashCode() }) { option ->
                val on = selected(option.value)
                Row(
                    Modifier.fillMaxWidth()
                        .clickable {
                            choose(option.value)
                            if (closesOnChoice) onDismiss()
                        }
                        .heightIn(min = 52.dp)
                        .padding(horizontal = 20.dp)
                        .semantics(mergeDescendants = true) { this.selected = on },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    option.icon?.let { Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) { it() } }
                    Column(Modifier.weight(1f)) {
                        Text(option.title, fontSize = 16.sp)
                        option.subtitle?.let {
                            Text(it, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant)
                        }
                    }
                    if (on) Icon(Icons.Outlined.Check, "Selected", Modifier.size(18.dp), tint = MaterialTheme.colorScheme.primary)
                }
            }
            if (footer != null) item("footer") { footer() }
        }
    }
}

/** A confirmation for something that can't be taken back. */
@Composable
fun InternConfirm(
    title: String,
    message: String,
    action: String,
    destructive: Boolean = true,
    onDismiss: () -> Unit,
    confirm: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = {
            TextButton(onClick = {
                onDismiss()
                confirm()
            }) {
                Text(action, color = if (destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}

/** A failure from the last command on an Intern, until it's acknowledged. */
@Composable
fun InternFailureAlert(store: InternStore, internId: String, title: String) {
    val message = store.failure[internId] ?: return
    AlertDialog(
        onDismissRequest = { store.failure.remove(internId) },
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = { TextButton(onClick = { store.failure.remove(internId) }) { Text("OK") } },
    )
}
