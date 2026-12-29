package sh.zuse.android

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import sh.zuse.core.*

/** A comment or description body, drawn as GitHub does: Markdown, sections that fold, callouts. */
@Composable
fun PullRequestMarkdownText(markdown: String) {
    PullRequestBlocks(remember(markdown) { PullRequestMarkdown.blocks(markdown) })
}

@Composable
private fun PullRequestBlocks(blocks: List<PullRequestBlock>, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        blocks.forEach { block ->
            when (block) {
                is PullRequestBlock.Text -> Markdown(block.markdown)
                is PullRequestBlock.Section -> PullRequestSection(block)
                is PullRequestBlock.Quote ->
                    PullRequestBlocks(block.content, Modifier.leadingBar(MaterialTheme.colorScheme.outlineVariant))
                is PullRequestBlock.Alert ->
                    Column(
                        Modifier.leadingBar(block.kind.tint),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(7.dp),
                        ) {
                            Icon(block.kind.icon, null, Modifier.size(16.dp), tint = block.kind.tint)
                            Text(block.kind.name, fontSize = 14.sp, fontWeight = FontWeight.SemiBold, color = block.kind.tint)
                        }
                        PullRequestBlocks(block.content)
                    }
            }
        }
    }
}

/** A `<details>` section: its title, and what it holds once opened. */
@Composable
private fun PullRequestSection(section: PullRequestBlock.Section) {
    var open by rememberSaveable(section.title) { mutableStateOf(section.open) }
    val turn by animateFloatAsState(if (open) 180f else 0f, label = "section")
    Column {
        Row(
            Modifier.fillMaxWidth()
                .clickable(role = Role.Button) { open = !open }
                .semantics { stateDescription = if (open) "Expanded" else "Collapsed" }
                .padding(vertical = 9.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                ZuseIcons.AltArrowDown,
                null,
                Modifier.padding(top = 3.dp).size(14.dp).rotate(turn),
                tint = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            Text(
                remember(section.title) { PullRequestMarkdown.plainTitle(section.title) },
                Modifier.weight(1f),
                fontSize = 15.sp,
                lineHeight = 20.sp,
                fontWeight = FontWeight.Medium,
            )
        }
        AnimatedVisibility(open) {
            PullRequestBlocks(section.content, Modifier.padding(start = 22.dp, top = 4.dp, bottom = 4.dp))
        }
    }
}

/** A rounded bar down the reading edge, with the content set in from it. */
private fun Modifier.leadingBar(tint: Color): Modifier =
    drawBehind {
            val width = 3.dp.toPx()
            val start = if (layoutDirection == LayoutDirection.Rtl) size.width - width else 0f
            drawRoundRect(tint, Offset(start, 0f), Size(width, size.height), CornerRadius(width / 2))
        }
        .padding(start = 14.dp)

private val PullRequestAlert.icon: ImageVector
    get() =
        when (this) {
            PullRequestAlert.Note -> ZuseIcons.InfoCircle
            PullRequestAlert.Tip -> ZuseIcons.CheckCircle
            PullRequestAlert.Important -> ZuseIcons.ChatRoundLine
            PullRequestAlert.Warning -> ZuseIcons.DangerTriangle
            PullRequestAlert.Caution -> ZuseIcons.AlertCircle
        }

private val PullRequestAlert.tint: Color
    get() =
        when (this) {
            PullRequestAlert.Note -> Color(0xFF2F7DE1)
            PullRequestAlert.Tip -> PullRequestTint.open
            PullRequestAlert.Important -> PullRequestTint.merged
            PullRequestAlert.Warning -> PullRequestTint.attention
            PullRequestAlert.Caution -> PullRequestTint.closed
        }
