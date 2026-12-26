package sh.zuse.android

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.unit.dp
import org.junit.*
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** A chat laid out from the bottom, whose newest rows are of several kinds. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ChatFollowingTests {
    @get:Rule val compose = createComposeRule()

    private var messages by mutableStateOf((1..30).map { "message $it" })
    private var sending by mutableStateOf(listOf<String>())
    private var sends by mutableStateOf(0)

    @Before
    fun shows() {
        compose.setContent {
            val list = rememberLazyListState()
            rememberChatFollowing(list, sends)
            LazyColumn(Modifier.size(300.dp, 400.dp).testTag("chat"), list, reverseLayout = true) {
                items(sending.asReversed(), key = { it }) { Row(it) }
                items(messages.asReversed(), key = { it }) { Row(it) }
            }
        }
        compose.onNodeWithText("message 30").assertIsDisplayed()
    }

    @Composable private fun Row(text: String) = Text(text, Modifier.height(80.dp))

    private fun scrollBack() {
        compose.onNodeWithTag("chat").performTouchInput { swipeDown() }
        compose.waitForIdle()
        compose.onNodeWithText("message 30").assertDoesNotExist()
    }

    private fun shown(text: String) = compose.onNodeWithText(text).assertIsDisplayed()

    @Test
    fun aRowOfAnyKindIsShownAsItComesIn() {
        sending = listOf("just sent")
        shown("just sent")
        sending = sending + "sent after it"
        shown("sent after it")
        messages = messages + "a reply"
        sending = listOf()
        shown("a reply")
    }

    @Test
    fun whatComesInLeavesAReaderWhereTheyAre() {
        scrollBack()
        val seen = messages.filter { compose.onAllNodesWithText(it).fetchSemanticsNodes().isNotEmpty() }
        messages = messages + "a reply"
        sending = listOf("from elsewhere")
        compose.waitForIdle()
        seen.forEach { compose.onNodeWithText(it).assertExists() }
        compose.onNodeWithText("a reply").assertDoesNotExist()
        compose.onNodeWithText("from elsewhere").assertDoesNotExist()
    }

    @Test
    fun theReadersOwnMessageBringsThemToTheEnd() {
        scrollBack()
        sending = listOf("my own")
        sends++
        shown("my own")
        messages = messages + "its reply"
        sending = listOf()
        shown("its reply")
    }

    @Test
    fun scrollingToTheEndFollowsAgain() {
        scrollBack()
        repeat(3) { compose.onNodeWithTag("chat").performTouchInput { swipeUp() } }
        shown("message 30")
        messages = messages + "a reply"
        shown("a reply")
    }
}
