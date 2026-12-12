package sh.zuse.android

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import sh.zuse.core.*

/**
 * Opens a pull request link in the app. Markdown links read it, so a pull request tapped in a chat
 * or a comment opens natively; without one they open in the browser.
 */
val LocalPullRequestOpener = staticCompositionLocalOf<((PullRequestLink) -> Unit)?> { null }

/** State colours shared by every pull request surface. */
object PullRequestTint {
    val open = Color(0xFF29A04A)
    val merged = Color(0xFF824FDB)
    val closed = Color(0xFFD93D38)
    val addition = Color(0xFF219945)
    val deletion = Color(0xFFD63B33)
    val attention = Color(0xFFDB730D)

    @Composable
    fun state(state: PullRequestState, draft: Boolean): Color =
        when (state) {
            PullRequestState.Merged -> merged
            PullRequestState.Closed -> closed
            PullRequestState.Open -> if (draft) MaterialTheme.colorScheme.onSurfaceVariant else open
        }
}

/**
 * The pull request mark, tinted and shaped by state: two commits joined by a branch, open (an arrow
 * back to the base), merged (the branch folds in) or closed (a cross where the arrow was).
 */
@Composable
fun PullRequestGlyph(state: PullRequestState, draft: Boolean = false, size: Dp = 15.dp) {
    val tint = PullRequestTint.state(state, draft)
    val label =
        when (state) {
            PullRequestState.Merged -> "Merged"
            PullRequestState.Closed -> "Closed"
            PullRequestState.Open -> if (draft) "Draft" else "Open"
        }
    Canvas(Modifier.size(size).semantics { contentDescription = label }) {
        val scale = this.size.minDimension / 16f
        fun p(x: Float, y: Float) = Offset(x * scale, y * scale)
        val stroke = Stroke(width = maxOf(1.3f * density, this.size.minDimension / 10f), cap = StrokeCap.Round, join = StrokeJoin.Round)
        fun ring(x: Float, y: Float) = drawCircle(tint, 2f * scale, p(x, y), style = stroke)
        val path = Path()
        ring(4f, 3.5f)
        ring(4f, 12.5f)
        path.moveTo(4f * scale, 5.5f * scale)
        path.lineTo(4f * scale, 10.5f * scale)
        when (state) {
            PullRequestState.Open -> {
                ring(12f, 12.5f)
                path.moveTo(12f * scale, 10.5f * scale)
                path.lineTo(12f * scale, 6.5f * scale)
                path.quadraticTo(12f * scale, 3.5f * scale, 9.5f * scale, 3.5f * scale)
                path.lineTo(7.5f * scale, 3.5f * scale)
                path.moveTo(9.5f * scale, 1.5f * scale)
                path.lineTo(7.5f * scale, 3.5f * scale)
                path.lineTo(9.5f * scale, 5.5f * scale)
            }
            PullRequestState.Merged -> {
                ring(12f, 8f)
                path.moveTo(4f * scale, 5.5f * scale)
                path.quadraticTo(4.5f * scale, 8f * scale, 10f * scale, 8f * scale)
            }
            PullRequestState.Closed -> {
                ring(12f, 12.5f)
                path.moveTo(12f * scale, 10.5f * scale)
                path.lineTo(12f * scale, 8f * scale)
                path.moveTo(10.5f * scale, 2f * scale)
                path.lineTo(13.5f * scale, 5f * scale)
                path.moveTo(13.5f * scale, 2f * scale)
                path.lineTo(10.5f * scale, 5f * scale)
            }
        }
        drawPath(path, tint, style = stroke)
    }
}

/** A GitHub avatar, or a tinted initial while it loads or when there is none. */
@Composable
fun PullRequestAvatar(actor: PullRequestActor, size: Dp = 18.dp) {
    val shape = RoundedCornerShape(size * .28f)
    val context = LocalContext.current
    val url = actor.avatarUrl
    if (url != null) LaunchedEffect(url) { AccountPictures.load(context, url) }
    val image = url?.let { AccountPictures.images[it] }
    Box(
        Modifier.size(size).clip(shape).border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .08f), shape),
        contentAlignment = Alignment.Center,
    ) {
        if (image != null) Image(image, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
        else {
            val name = actor.displayName
            val palette =
                listOf(0xFFF08A24, 0xFFE0457B, 0xFF9B59D0, 0xFF5B5FD6, 0xFF2BA8A0, 0xFF3CC5A0, 0xFF3B82F6, 0xFFA0703C, 0xFF29B6D8)
            val index = name.fold(0) { hash, c -> (hash * 31 + c.code) and 0xFFFF }
            val color = if (actor.isBot) Color.Gray else Color(palette[index % palette.size])
            Box(Modifier.fillMaxSize().background(color.copy(alpha = .85f)), contentAlignment = Alignment.Center) {
                if (actor.isBot) Icon(Icons.Outlined.SmartToy, null, Modifier.size(size * .55f), tint = Color.White)
                else
                    Text(
                        name.take(1).uppercase(),
                        color = Color.White,
                        fontSize = (size.value * .52f).sp,
                        fontWeight = FontWeight.Bold,
                    )
            }
        }
    }
}

/** A small grey token on the detail card: status, branch, size, reviewers. */
@Composable
fun PullRequestChip(content: @Composable RowScope.() -> Unit) {
    Row(
        Modifier.heightIn(min = 30.dp)
            .clip(RoundedCornerShape(9.dp))
            .background(MaterialTheme.colorScheme.onSurface.copy(alpha = .055f))
            .padding(horizontal = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        ProvideTextStyle(MaterialTheme.typography.bodyMedium.copy(fontSize = 14.sp)) { content() }
    }
}

/** `+815 −120`, green and red. */
@Composable
fun PullRequestLineCounts(additions: Int, deletions: Int, size: TextUnit = 14.sp) {
    Row(
        Modifier.semantics(mergeDescendants = true) { contentDescription = "$additions additions, $deletions deletions" },
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text("+%,d".format(additions), color = PullRequestTint.addition, fontSize = size, fontWeight = FontWeight.Medium)
        Text("−%,d".format(deletions), color = PullRequestTint.deletion, fontSize = size, fontWeight = FontWeight.Medium)
    }
}

/** A rounded card on the page background. */
@Composable
fun PullRequestCard(
    modifier: Modifier = Modifier,
    padding: Dp = 14.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val shape = RoundedCornerShape(18.dp)
    Column(
        modifier.fillMaxWidth()
            .clip(shape)
            .background(MaterialTheme.colorScheme.surfaceContainer)
            .border(.5.dp, MaterialTheme.colorScheme.onSurface.copy(alpha = .05f), shape)
            .padding(padding),
        verticalArrangement = Arrangement.spacedBy(10.dp),
        content = content,
    )
}

/** Explains why pull requests can't be shown, with a way forward. */
@Composable
fun PullRequestUnavailable(
    title: String,
    message: String,
    icon: androidx.compose.ui.graphics.vector.ImageVector = Icons.Outlined.MergeType,
    retry: (() -> Unit)? = null,
) {
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(icon, null, Modifier.size(36.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = .55f))
        Text(title, fontSize = 19.sp, fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(
            message,
            fontSize = 15.sp,
            lineHeight = 21.sp,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        if (retry != null) OutlinedButton(onClick = retry) { Text("Try again") }
    }
}

/** A comment or description body: GitHub Markdown, with its HTML turned into Markdown. */
@Composable
fun PullRequestMarkdownText(markdown: String) {
    val cleaned = remember(markdown) { PullRequestMarkdown.clean(markdown) }
    Markdown(cleaned)
}

@Composable
fun PullRequestCheckIcon(outcome: PullRequestCheckOutcome, size: Dp = 15.dp, muted: Boolean = false) {
    val (icon, tint) =
        when (outcome) {
            PullRequestCheckOutcome.Passed ->
                if (muted) Icons.Outlined.TripOrigin to MaterialTheme.colorScheme.onSurfaceVariant
                else Icons.Outlined.CheckCircle to PullRequestTint.open
            PullRequestCheckOutcome.Failed -> Icons.Outlined.Cancel to PullRequestTint.deletion
            PullRequestCheckOutcome.Pending -> Icons.Outlined.Schedule to PullRequestTint.attention
            PullRequestCheckOutcome.Skipped -> Icons.Outlined.RemoveCircleOutline to MaterialTheme.colorScheme.onSurfaceVariant
        }
    Icon(icon, null, Modifier.size(size), tint = tint)
}

/** A small tinted capsule, like "Resolved" or "bot". */
@Composable
fun PullRequestTag(text: String, tint: Color) {
    Text(
        text,
        Modifier.clip(RoundedCornerShape(50)).background(tint.copy(alpha = .1f)).padding(horizontal = 6.dp, vertical = 2.dp),
        fontSize = 11.sp,
        fontWeight = FontWeight.Medium,
        color = tint,
    )
}

/** Placeholder bars while the first read is in flight. */
@Composable
fun PullRequestSkeleton() {
    val fill = MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)
    Column(
        Modifier.fillMaxWidth().padding(16.dp).semantics { contentDescription = "Loading pull request" },
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        listOf(300, 200, 160).forEach { width ->
            Box(Modifier.widthIn(max = width.dp).fillMaxWidth().height(18.dp).clip(RoundedCornerShape(9.dp)).background(fill))
        }
        Box(Modifier.fillMaxWidth().height(110.dp).clip(RoundedCornerShape(18.dp)).background(fill))
        repeat(4) { index ->
            Box(
                Modifier.widthIn(max = if (index == 3) 180.dp else 340.dp)
                    .fillMaxWidth()
                    .height(13.dp)
                    .clip(RoundedCornerShape(6.dp))
                    .background(fill)
            )
        }
    }
}

/** Placeholder rows while a list loads. */
@Composable
fun PullRequestLoadingRows(count: Int = 6) {
    val fill = MaterialTheme.colorScheme.onSurface.copy(alpha = .07f)
    Column(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(18.dp)) {
        repeat(count) { index ->
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(18.dp).clip(RoundedCornerShape(9.dp)).background(fill))
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(Modifier.width(if (index % 2 == 0) 240.dp else 190.dp).height(14.dp).clip(RoundedCornerShape(7.dp)).background(fill))
                    Box(Modifier.width(140.dp).height(10.dp).clip(RoundedCornerShape(5.dp)).background(fill))
                }
            }
        }
    }
}
