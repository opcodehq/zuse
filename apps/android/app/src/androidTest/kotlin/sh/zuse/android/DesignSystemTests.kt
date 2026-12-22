package sh.zuse.android

import androidx.compose.runtime.*
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** The grouped sheet, its rows and the confirmation. Pass `-e hold 4000` to keep each on screen. */
class DesignSystemTests {
    @get:Rule val compose = createComposeRule()

    private fun hold() {
        compose.waitForIdle()
        InstrumentationRegistry.getArguments().getString("hold")?.toLong()?.let(Thread::sleep)
    }

    @Test
    fun sheetRowsSearchAndRespectDisabled() {
        val taps = mutableListOf<String>()
        var query by mutableStateOf("")
        compose.setContent {
            ZuseTheme {
                ZuseSheet("Open", { taps += "close" }) {
                    SheetSearchField(query, { query = it })
                    GroupedSection { GroupedRow("Changes", ZuseIcons.DiffPlusMinus, chevron = true) { taps += "changes" } }
                    GroupedSection {
                        GroupedRow("Terminals", ZuseIcons.Terminal, value = "3", chevron = true) { taps += "terminals" }
                        GroupedRow("Files", ZuseIcons.FolderOpen, enabled = false) { taps += "files" }
                    }
                    GroupedSection("Permissions") {
                        GroupedRow("Ask first", ZuseIcons.AccessAuto, selected = true) {}
                        GroupedRow("Delete", ZuseIcons.TrashBinMinimalistic, destructive = true) {}
                    }
                }
            }
        }
        hold()
        compose.onNodeWithText("Terminals").performClick()
        compose.onNodeWithText("Files").assertIsNotEnabled()
        compose.onNodeWithText("Ask first").assertIsSelected()
        compose.onNodeWithContentDescription("Search").performTextInput("term")
        assertEquals("term", query)
        compose.onNodeWithContentDescription("Close").performClick()
        assertEquals(listOf("terminals", "close"), taps)
    }

    @Test
    fun confirmKeepsItsChoicesApartAndWaitsWhileBusy() {
        val taps = mutableListOf<String>()
        var busy by mutableStateOf(false)
        compose.setContent {
            ZuseTheme {
                ZuseConfirm(
                    "Sign out?",
                    "Cloud chats disappear from this phone until you sign in again.",
                    "Sign out",
                    onConfirm = { taps += "confirm" },
                    onDismiss = { taps += "cancel" },
                    busy = busy,
                )
            }
        }
        hold()
        compose.onNodeWithText("Cancel").performClick()
        compose.onNodeWithText("Sign out").performClick()
        busy = true
        compose.onNodeWithText("Cancel").assertIsNotEnabled()
        assertEquals(listOf("cancel", "confirm"), taps)
    }

    @Test
    fun noticeHasOneButton() {
        var closed = false
        compose.setContent { ZuseTheme { ZuseNotice("Couldn’t pause", "Try again in a moment.") { closed = true } } }
        hold()
        compose.onNodeWithText("Cancel").assertDoesNotExist()
        compose.onNodeWithText("OK").performClick()
        assertEquals(true, closed)
    }
}
