package sh.zuse.android

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.viewModelScope
import sh.zuse.core.*

/**
 * Pull request panes beside a chat: one pull request, by URL, and a picker tile for the pull request
 * of the chat's checkout and branch.
 */
fun registerPullRequestPanes() {
    ChatPaneProviders.content[ChatPaneKind.PullRequest] = { scope, pane ->
        val link = PullRequestLink.parse(pane.target)
        if (link == null)
            PaneUnavailable(pane.kind.icon, "This isn't a GitHub pull request link.")
        else PullRequestDetailScreen(scope.workspace.pullRequests, link, embedded = true)
    }
    ChatPaneProviders.tiles += { scope ->
        val store = scope.workspace.pullRequests
        store.refreshCheckout(scope.chatId, scope.workspace.viewModelScope)
        val pull = store.checkouts[scope.chatId]
        if (pull == null || !store.available) emptyList()
        else listOf(ChatPaneTile(ChatPaneKind.PullRequest, "Pull request #${pull.number}", target = pull.url))
    }
}

/** A pull request link tapped in a chat or comment, shown over the app with its own back stack. */
@Composable
internal fun PullRequestLinkedHost(workspace: WorkspaceViewModel) {
    val store = workspace.pullRequests
    val first = store.linked ?: return
    var stack by remember(first.url) { mutableStateOf(listOf(first.url)) }
    val close = { store.linked = null }
    Dialog(
        onDismissRequest = close,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Box(Modifier.fillMaxSize().systemBarsPadding()) {
                BackHandler { if (stack.size > 1) stack = stack.dropLast(1) else close() }
                val push: (PullRequestLink) -> Unit = { link -> if (stack.last() != link.url) stack = stack + link.url }
                CompositionLocalProvider(LocalPullRequestOpener provides push) {
                    val top = PullRequestLink.parse(stack.last()) ?: first
                    key(top.url) {
                        PullRequestDetailScreen(
                            store,
                            top,
                            onBack = { if (stack.size > 1) stack = stack.dropLast(1) else close() },
                        )
                    }
                }
            }
        }
    }
}
