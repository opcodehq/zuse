package sh.zuse.android

import android.appwidget.AppWidgetManager
import android.graphics.RectF
import android.os.Bundle
import android.util.SizeF
import android.view.View
import android.view.ViewGroup
import android.widget.Chronometer
import android.widget.FrameLayout
import android.widget.ImageView
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import sh.zuse.core.ProgressChat
import sh.zuse.core.ProgressPicture
import sh.zuse.core.ProgressState
import sh.zuse.core.ProgressUpdate.Shown

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 35])
class ProgressWidgetTests {
    private val app = ApplicationProvider.getApplicationContext<android.app.Application>()
    private val now = System.currentTimeMillis()
    private val picture = WidgetSamples.chats(now)
    private val settings = "Settings page, 3 of 5 steps done, Needs your answer"
    private val search = "Speed up search, 2 of 5 steps done, Run the tests"
    private val notes = "Release notes, 1 of 6 steps done, Write a draft"

    private fun draw(shown: Shown, width: Float = 340f, height: Float = 170f): View =
        ProgressWidget.views(app, shown, SizeF(width, height), now).apply(app, FrameLayout(app))

    /** What a screen reader says of every part, in order. A running clock is "clock". */
    private fun View.parts(): List<String> =
        when {
            visibility != View.VISIBLE -> emptyList()
            this is ViewGroup -> (0 until childCount).flatMap { getChildAt(it).parts() }
            this is Chronometer -> listOf("clock")
            else -> listOfNotNull(contentDescription?.toString())
        }

    @Test
    fun everyChatIsALaneThatOpensIt() {
        val widget = draw(Shown.Chats(picture, null)) as ViewGroup
        assertEquals(listOf(settings, search, notes), widget.parts())
        assertTrue((0 until 3).all { widget.getChildAt(it).hasOnClickListeners() })
    }

    @Test
    fun chatsWithoutRoomAreCounted() {
        assertEquals(listOf("$settings, and 2 more running"), draw(Shown.Chats(picture, null), height = 48f).parts())
        assertEquals(
            listOf(settings, "$search, and 1 more running"),
            draw(Shown.Chats(picture, null), height = 110f).parts(),
        )
    }

    @Test
    fun aSmallWidgetIsTheChatThatMattersMost() =
        assertEquals(listOf(settings), draw(Shown.Chats(picture, null), width = 160f).parts())

    @Test
    fun aTallOneHasClocksStepsAndTheOthers() {
        assertEquals(listOf(settings, search, notes), draw(Shown.Chats(picture, null), height = 340f).parts() - "clock")
        val alone = Shown.Chats(WidgetSamples.chats(now, 1), null)
        val steps = "Find the slow query done, Add an index done, Run the tests, Update the docs, Open a pull request"
        assertEquals(listOf(search, "clock", steps), draw(alone, height = 340f).parts())
    }

    @Test
    fun oldNewsHasNoClock() {
        val alone = WidgetSamples.chats(now, 1)
        val unplanned = alone.copy(chats = alone.chats.map { it.copy(run = null, steps = null) })
        for (shown in listOf(alone, unplanned)) for (height in listOf(48f, 130f, 340f)) {
            assertFalse("clock" in draw(Shown.Chats(shown, asOf = now - 700_000), height = height).parts())
        }
        // Without a plan the time is all there is to say.
        assertTrue("clock" in draw(Shown.Chats(unplanned, null), height = 48f).parts())
    }

    @Test
    fun withNothingToShowItSaysWhy() {
        for (height in listOf(48f, 130f, 340f)) for (width in listOf(150f, 340f)) {
            assertEquals(listOf("Nothing running"), draw(Shown.Nothing, width, height).parts())
            assertEquals(listOf("Open Zuse for the latest"), draw(Shown.Outdated, width, height).parts())
        }
    }

    /** Whatever a person makes of it, and whatever is known of a chat. */
    @Test
    fun itFitsEverySize() {
        val chats = picture.chats + picture.chats.map { it.copy(run = null, steps = null) }
        for (state in ProgressState.entries) for (chat in chats) {
            val alone = ProgressPicture(listOf(chat.copy(state = state)), if (state.live) 1 else 0, 0)
            for (width in listOf(110f, 200f, 420f)) for (height in listOf(48f, 72f, 100f, 130f, 230f, 266f, 340f, 600f)) {
                val widget = draw(Shown.Chats(alone, null), width, height)
                val density = app.resources.displayMetrics.density
                widget.measure(
                    View.MeasureSpec.makeMeasureSpec((width * density).toInt(), View.MeasureSpec.EXACTLY),
                    View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED),
                )
                // The box of a running clock may stand out a little; its digits do not.
                assertTrue("$width by $height", widget.measuredHeight <= height * density + 3)
            }
        }
    }

    /** On a screen where a dp is no whole number of pixels, as on most phones. */
    @Test
    @Config(qualifiers = "420dpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun itStaysSharpBetweenPixels() {
        val density = app.resources.displayMetrics.density
        val exactly = { dp: Float -> View.MeasureSpec.makeMeasureSpec((dp * density).toInt(), View.MeasureSpec.EXACTLY) }
        val widget = draw(Shown.Chats(picture, null), 360f, 223f) as ViewGroup
        widget.measure(exactly(360f), exactly(223f))
        for (lane in 0 until 3) {
            val shown = widget.getChildAt(lane).findViewById<ImageView>(R.id.picture)
            assertEquals(shown.drawable.intrinsicWidth, shown.measuredWidth)
            assertEquals(shown.drawable.intrinsicHeight, shown.measuredHeight)
        }

        val box = RectF(0f, 0f, 96f, 32f)
        val dots = WidgetSheet.picture(app, 96f, 32f) { tile(box, Fill.endless(WidgetSheet.CITRON), radius = 0f) }
        val colors = IntArray(dots.width * dots.height)
        dots.getPixels(colors, 0, dots.width, 0, 0, dots.width, dots.height)
        assertEquals(setOf(WidgetSheet.TILE, WidgetSheet.CITRON), colors.toSet())
    }

    @Test
    fun aHomeScreenThatSaysNoSizeGetsOne() {
        assertEquals(listOf(SizeF(340f, 150f)), sizes(Bundle()).distinct())
        val options = Bundle()
        options.putInt(AppWidgetManager.OPTION_APPWIDGET_MIN_WIDTH, 300)
        options.putInt(AppWidgetManager.OPTION_APPWIDGET_MAX_WIDTH, 600)
        options.putInt(AppWidgetManager.OPTION_APPWIDGET_MIN_HEIGHT, 90)
        options.putInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 200)
        assertEquals(listOf(SizeF(300f, 200f), SizeF(600f, 90f)), sizes(options))
    }
}
