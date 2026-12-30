package sh.zuse.core

import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.*
import org.junit.Test
import sh.zuse.core.AgentWidget.Entry
import sh.zuse.core.AgentWidget.Item
import sh.zuse.core.AgentWidget.Style
import sh.zuse.core.AgentWidget.Tone
import sh.zuse.core.WidgetShelf.Shown

class AgentWidgetTests {
    private fun json(
        id: String = "widget-1",
        title: String = "Pull requests",
        at: Long = 1,
        items: String = """[{"type":"text","text":"3 open"}]""",
    ): JsonObject =
        WireJson.parseToJsonElement(
            """{"id":"$id","title":"$title","chatId":"chat","updatedAt":$at,"items":$items}"""
        ) as JsonObject

    private fun items(items: String) = AgentWidget.read(json(items = items))?.items

    @Test
    fun everyKindOfItemIsRead() =
        assertEquals(
            listOf(
                Item.Words("Ships on Friday", Style.Title),
                Item.Row(listOf(Item.Number("3", "Open", Tone.Bad))),
                Item.Gauge("Tests", 0.756, "76%"),
                Item.Entries(listOf(Entry("Fix the login page", done = false, link = "https://example.com/1"))),
                Item.Button("Ask"),
            ),
            items(
                """[{"type":"text","text":"Ships on Friday","style":"title"},
                    {"type":"row","items":[{"type":"number","value":"3","label":"Open","tone":"bad"}]},
                    {"type":"gauge","label":"Tests","value":0.756},
                    {"type":"list","items":[{"text":"Fix the login page","done":false,"link":"https://example.com/1"}]},
                    {"type":"button","label":"Ask"}]"""
            ),
        )

    @Test
    fun whatANewerZuseAddedIsLeftOut() =
        assertEquals(
            listOf(Item.Words("Known"), Item.Button("Go")),
            items(
                """[{"type":"map"},{"type":"text","text":"Known","tone":"sparkling","style":"huge"},
                    {"type":"button","label":"Go","link":"tel:112"}]"""
            ),
        )

    @Test
    fun aCardIsReadFromItsBlock() {
        val quoted = WireJson.encodeToString(json().toString())
        assertEquals(json(), AgentWidget.card("root = PhoneWidget($quoted)"))
        assertNull(AgentWidget.card("""root = Stat("Open", "3")"""))
        assertNull(AgentWidget.card("""root = PhoneWidget("not json")"""))
    }

    @Test
    fun aComputersListReplacesItsOldOne() {
        val shelf =
            WidgetShelf()
                .replace("laptop", listOf(json("a", at = 1), json("b", at = 2)))
                .replace("desktop", listOf(json("c", at = 3)))
        assertEquals(listOf("c", "b", "a"), shelf.all.map { it.id })
        val later = shelf.replace("laptop", listOf(json("a", "Renamed", at = 4)))
        assertEquals(listOf("a", "c"), later.all.map { it.id })
        assertEquals("Renamed", later.widget("a")?.title)
        assertEquals(listOf("c"), later.forget { it == "laptop" }.all.map { it.id })
    }

    @Test
    fun aCloudWidgetIsKeptOnceAddedAndThenFollowsItsChat() {
        assertEquals(WidgetShelf(), WidgetShelf().update(json("a")))
        val shelf =
            WidgetShelf()
                .choose(json("a", at = 1), WidgetShelf.CLOUD)
                .update(json("a", "Newer", at = 3))
                .update(json("a", "An old card further up", at = 2))
        assertEquals("Newer", shelf.widget("a")?.title)
        assertEquals(WidgetShelf.CLOUD, shelf.source("a"))
        assertEquals(emptyList<AgentWidget>(), shelf.remove("a").all)
    }

    @Test
    fun aNewPlaceStartsWithTheChosenWidgetAndKeepsIt() {
        val shelf = WidgetShelf().replace("laptop", listOf(json("a", at = 1), json("b", at = 2)))
        assertEquals(Shown.Nothing, shelf.at(7))
        val placed = shelf.placeNew(listOf(7)).choose(json("a", at = 1), "laptop").placeNew(listOf(7, 8))
        assertEquals("b", (placed.at(7) as Shown.Widget).widget.id)
        assertEquals("a", (placed.at(8) as Shown.Widget).widget.id)
        assertEquals("b", (placed.choose("b").placeNew(listOf(9)).at(9) as Shown.Widget).widget.id)
        assertEquals("a", (placed.place(7, "a").at(7) as Shown.Widget).widget.id)
        assertEquals(Shown.Gone, placed.remove("b").at(7))
        assertEquals(Shown.Nothing, placed.clear(listOf(7)).at(7))
        assertEquals(WidgetShelf(), WidgetShelf().placeNew(listOf(7)))
    }

    @Test
    fun aShelfSurvivesBeingSaved() {
        val shelf = WidgetShelf().choose(json("a"), WidgetShelf.CLOUD).placeNew(listOf(7))
        assertEquals(shelf, WireJson.decodeFromString<WidgetShelf>(WireJson.encodeToString(shelf)))
    }

    @Test
    fun onlyItsOwnLinksOpen() {
        val widget =
            AgentWidget.read(
                json(
                    items =
                        """[{"type":"list","items":[{"text":"One","link":"https://example.com/a?b=c"}]},
                            {"type":"row","items":[{"type":"button","label":"Go","link":"https://example.com/go"}]}]"""
                )
            )!!
        assertTrue(widget.opens("https://example.com/a?b=c"))
        assertTrue(widget.opens("https://example.com/go"))
        assertFalse(widget.opens("https://example.org"))
    }
}
