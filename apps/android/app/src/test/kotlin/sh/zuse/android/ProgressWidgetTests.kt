package sh.zuse.android

import android.view.View
import android.view.ViewGroup
import android.widget.Chronometer
import android.widget.FrameLayout
import android.widget.TextView
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressPicture
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressUpdate.Shown

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 35])
class ProgressWidgetTests {
    private val app = ApplicationProvider.getApplicationContext<android.app.Application>()
    private val now = System.currentTimeMillis()
    private val picture =
        ProgressPicture(
            listOf(
                ProgressChat("a", ProgressState.Waiting, now, "Fix the login page"),
                ProgressChat("b", ProgressState.Working, now, "Update the docs"),
            ),
            working = 2,
            waiting = 1,
        )

    private fun draw(shown: Shown, rows: Int = 3): View =
        ProgressWidget.views(app, shown, rows, now).apply(app, FrameLayout(app))

    /** Every text a person can see, in order. A running clock is "clock". */
    private fun View.texts(): List<String> =
        when {
            visibility != View.VISIBLE -> emptyList()
            this is ViewGroup -> (0 until childCount).flatMap { getChildAt(it).texts() }
            this is Chronometer -> listOf("clock")
            this is TextView -> listOf(text.toString())
            else -> emptyList()
        }

    @Test
    fun aTallWidgetListsTheChats() =
        assertEquals(
            listOf("1 needs you, 2 working", "+1 more", "Fix the login page", "Needs you", "Update the docs", "clock"),
            draw(Shown.Chats(picture, null)).texts(),
        )

    @Test
    fun aLowWidgetShowsTheChatThatMattersMost() =
        assertEquals(
            listOf("Fix the login page", "Needs you"),
            draw(Shown.Chats(picture, null), rows = 1).texts(),
        )

    @Test
    fun chatsWithoutRoomAreCounted() {
        val third = ProgressChat("c", ProgressState.Working, now, "Speed up search")
        val texts = draw(Shown.Chats(picture.copy(chats = picture.chats + third), null), rows = 2).texts()
        assertTrue("+1 more" in texts)
        assertFalse("Speed up search" in texts)
    }

    @Test
    fun oldNewsHasATimeAndNoClock() {
        val texts = draw(Shown.Chats(picture, asOf = now - 700_000)).texts()
        assertFalse("clock" in texts)
        assertTrue(texts.any { it.startsWith("at ") })
    }

    @Test
    fun withNothingToShowItSaysWhy() {
        for (rows in 1..3) {
            assertEquals(listOf("Nothing running"), draw(Shown.Nothing, rows).texts())
            assertEquals(listOf("Open Zuse for the latest"), draw(Shown.Outdated, rows).texts())
        }
    }
}
