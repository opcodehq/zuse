package sh.zuse.android

import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.TextView
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import sh.zuse.core.AgentWidget
import sh.zuse.core.WidgetShelf.Shown

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28, 35])
class AgentHomeWidgetTests {
    private val app = ApplicationProvider.getApplicationContext<android.app.Application>()
    private val widgets = WidgetSamples.widgets.map { AgentWidget.read(it)!! }

    private fun draw(shown: Shown): View = AgentHomeWidget.views(app, 7, shown, 340f).apply(app, FrameLayout(app))

    /** The texts of every line, as the Home Screen draws it. */
    private fun lines(widget: AgentWidget): List<List<String>> {
        val lines = AgentHomeWidget.lines(app, widget, 324f)
        return (0 until lines.itemCount).map { lines.getItemView(it).apply(app, FrameLayout(app)).texts() }
    }

    private fun View.texts(): List<String> =
        when {
            visibility != View.VISIBLE -> emptyList()
            this is ViewGroup -> (0 until childCount).flatMap { getChildAt(it).texts() }
            this is TextView -> listOf(text.toString())
            else -> listOfNotNull(contentDescription?.toString())
        }

    @Test
    fun everyItemIsALineAndEveryEntryOfAList() {
        assertEquals(
            listOf(
                listOf("4", "Open", "1", "Failed", "2", "To review"),
                listOf("Fix the login page", "Checks failed"),
                listOf("Add dark mode to the charts", "Approved"),
                listOf("Update the setup guide", "In review"),
                listOf("Open all"),
            ),
            lines(widgets[0]),
        )
        assertEquals(
            listOf(
                listOf("Ships on Friday"),
                listOf("Tests, 184 of 200"),
                listOf("Translations, 60%"),
                listOf("Done", "Write the release notes"),
                listOf("Not done", "Ask design for the pictures"),
                listOf("Ask about it"),
            ),
            lines(widgets[1]),
        )
    }

    @Test
    fun theTitleIsAboveTheLines() = assertEquals("Open pull requests", draw(Shown.Widget(widgets[0])).texts().first())

    @Test
    fun withoutAWidgetItSaysWhatToDo() {
        assertEquals(
            "Ask an agent for a widget, such as one with your open pull requests.",
            draw(Shown.Nothing).texts().last(),
        )
        assertEquals("This widget was deleted. Tap to pick another.", draw(Shown.Gone).texts().last())
    }
}
