package sh.zuse.android

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first

/**
 * Whether a chat laid out from the bottom stays at its latest row. It does, whatever kind of row
 * comes in or grows, until the reader scrolls back; it does again once they come to rest at the end,
 * or send something themselves.
 */
@Stable
class ChatFollowing internal constructor(private val list: LazyListState, private val near: Int) {
    var active by mutableStateOf(true)
        internal set

    /** Within a short distance of the end counts as reading the latest message. */
    val atLatest by derivedStateOf {
        list.firstVisibleItemIndex == 0 && list.firstVisibleItemScrollOffset <= near
    }

    /** The list is moving because of this, not because of the reader. */
    private var own = false

    private val behind: Boolean
        get() =
            active &&
                !list.isScrollInProgress &&
                list.layoutInfo.totalItemsCount > 0 &&
                (list.firstVisibleItemIndex != 0 || list.firstVisibleItemScrollOffset != 0)

    private suspend fun scrolling(scroll: suspend () -> Unit) {
        own = true
        try {
            scroll()
        } finally {
            own = false
        }
    }

    /** Back to the latest row, following it again. */
    suspend fun toLatest() {
        scrolling { list.animateScrollToItem(0) }
        active = true
    }

    /** What the reader sends is where they look next, even in the middle of a scroll. */
    internal suspend fun sent() {
        active = true
        scrolling { list.scrollToItem(0) }
    }

    /** Only the reader's own scrolling decides, and only where it comes to rest. */
    internal suspend fun watchReader() =
        snapshotFlow { list.isScrollInProgress }
            .drop(1)
            .collect { moving -> if (!own) active = !moving && atLatest }

    internal suspend fun keepUp() {
        while (true) {
            snapshotFlow { behind }.first { it }
            withFrameNanos {}
            if (behind) scrolling { list.scrollToItem(0) }
        }
    }
}

/** [sends] counts what the reader sent themselves: each one brings the chat to its end. */
@Composable
fun rememberChatFollowing(list: LazyListState, sends: Int): ChatFollowing {
    val near = with(LocalDensity.current) { 60.dp.roundToPx() }
    val following = remember(list) { ChatFollowing(list, near) }
    LaunchedEffect(following) { following.watchReader() }
    LaunchedEffect(following) { following.keepUp() }
    val before = remember(list) { sends }
    LaunchedEffect(following, sends) { if (sends != before) following.sent() }
    return following
}
