package sh.zuse.android

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import sh.zuse.core.*

/** Opens a chat by its id, for a message another chat sent. */
val LocalChatOpener = staticCompositionLocalOf<((String) -> Unit)?> { null }

/** Above a message: who sent it when that wasn't you, and what it carries for the agent. */
@Composable
fun MessageBadgeRow(user: TimelineUserText) {
    val origin = user.origin
    val sender = user.sender
    if (origin == null && sender == null && user.badges.isEmpty()) return
    val openChat = LocalChatOpener.current
    val openPullRequest = LocalPullRequestOpener.current
    val uri = LocalUriHandler.current
    var opened by remember(user) { mutableStateOf<MessageBadge?>(null) }
    FlowRow(
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (origin != null) {
            val github = origin.service == MessageOrigin.Service.GitHub
            BadgePill(
                origin.label,
                if (github) ZuseIcons.PullRequest else ZuseIcons.ChatRoundLine,
                "Open the pull request",
                origin.url?.let { url ->
                    {
                        val pull = PullRequestLink.parse(url)
                        if (pull != null && openPullRequest != null) openPullRequest(pull)
                        else runCatching { uri.openUri(url) }
                    }
                },
            )
        } else if (sender != null) {
            val chat = user.senderChatId
            BadgePill(
                sender,
                ZuseIcons.ChatRoundLine,
                "Open the chat that sent this",
                if (chat != null && openChat != null) ({ openChat(chat) }) else null,
            )
        }
        user.badges.forEach { badge ->
            BadgePill(
                badge.label,
                badge.icon,
                "Show what the agent was given",
                if (badge.body.isEmpty()) null else ({ opened = badge }),
            )
        }
    }
    opened?.let { badge ->
        ZuseSheet(badge.label, onDismiss = { opened = null }) { PullRequestMarkdownText(badge.body) }
    }
}

@Composable
private fun BadgePill(label: String, icon: ImageVector, action: String, onClick: (() -> Unit)?) {
    val scheme = MaterialTheme.colorScheme
    val content: @Composable () -> Unit = {
        Row(
            Modifier.height(28.dp).padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Icon(icon, null, Modifier.size(14.dp), tint = scheme.onSurfaceVariant)
            Text(
                label,
                Modifier.weight(1f, fill = false),
                style = MaterialTheme.typography.labelMedium,
                fontWeight = FontWeight.Medium,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
    val shape = CircleShape
    val fill = scheme.onSurface.copy(alpha = .05f)
    val border = BorderStroke(Dp.Hairline, scheme.onSurface.copy(alpha = .14f))
    if (onClick == null)
        Surface(shape = shape, color = fill, contentColor = scheme.onSurface, border = border, content = content)
    else
        // Taps reach past the pill on their own; reserving that room would push it off its message.
        CompositionLocalProvider(LocalMinimumInteractiveComponentSize provides Dp.Unspecified) {
            Surface(
                onClick = onClick,
                shape = shape,
                color = fill,
                contentColor = scheme.onSurface,
                border = border,
                modifier =
                    Modifier.semantics {
                        role = Role.Button
                        onClick(label = action, action = null)
                    },
                content = content,
            )
        }
}

private val MessageBadge.icon: ImageVector
    get() =
        when (kind) {
            MessageBadge.Kind.PullRequest -> ZuseIcons.PullRequest
            MessageBadge.Kind.Context -> ZuseIcons.Document
            MessageBadge.Kind.Comments -> ZuseIcons.PrComments
        }
