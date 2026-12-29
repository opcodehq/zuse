package sh.zuse.core

import kotlin.test.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.*
import kotlinx.coroutines.test.*
import kotlinx.serialization.json.*

/** The fixture is what a computer sends for `every-element.luau`; a Rust test keeps it so. */
@OptIn(ExperimentalCoroutinesApi::class)
class VisualTests {
    private val fixture =
        WireJson.parseToJsonElement(java.io.File("../../../crates/protocol/fixtures/visuals/every-element.json").readText())
    private val opened = VisualNode.parse(fixture.field("opened"))!!
    private val children = opened.children

    private inline fun <reified T : VisualKind> node(tree: VisualNode = opened): VisualNode {
        lateinit var found: VisualNode
        assertTrue(tree.any { node -> (node.kind is T).also { if (it) found = node } }, T::class.simpleName)
        return found
    }

    @Test
    fun `reads every element a computer sends`() {
        assertFalse(opened.any { it.kind is VisualKind.Unsupported })
        val text = children[1].kind as VisualKind.Text
        assertEquals("Before and after", text.spans.joinToString("") { it.text })
        assertEquals(VisualColor(VisualToken("Muted")), text.spans[0].style.color)
        assertEquals(700 to VisualColor(VisualToken("Accent")), text.spans[1].style.weight to text.spans[1].style.color)
        assertEquals(VisualKind.Tabs(listOf("Light", "Dark"), "Light", 0), children[2].kind)
        assertEquals(VisualKind.Image("light.png", "The card in Light", 320f), children[3].kind)
        val table = node<VisualKind.Table>()
        assertEquals("182", ((table.kind as VisualKind.Table).rows[0][1].kind as VisualKind.Text).spans.single().text)
        assertEquals("${table.path}/0/1", table.children[1].path)
        // Every node is found again by its path.
        opened.any { node -> false.also { assertSame(node, opened.at(node.path)) } }
        assertNull(opened.at("/99"))
        assertEquals("https://example.com", (node<VisualKind.Link>().kind as VisualKind.Link).url)
        assertEquals("Scene", (VisualNode.parse(WireJson.parseToJsonElement("""{"kind":{"Scene":{"height":10}}}"""))!!.kind as VisualKind.Unsupported).name)
        val script = VisualNode.parse(WireJson.parseToJsonElement("""{"kind":{"Link":{"label":"x","url":"javascript:alert(1)"}}}"""))
        assertNull((script!!.kind as VisualKind.Link).url)
    }

    @Test
    fun `controls take only what they offer`() {
        assertEquals(0, node<VisualKind.Tabs>().handler(VisualArgument.Text("Dark")))
        assertNull(node<VisualKind.Tabs>().handler(VisualArgument.Text("Sepia")))
        assertEquals(1, node<VisualKind.Slider>().handler(VisualArgument.Number(7.0)))
        assertNull(node<VisualKind.Slider>().handler(VisualArgument.Number(8.0)))
        assertNull(node<VisualKind.Button>().handler(VisualArgument.Bool(true)))
        val slider = node<VisualKind.Slider>().kind as VisualKind.Slider
        assertEquals(listOf(1.0, 4.0, 7.0), listOf(-3.0, 4.4, 90.0).map(slider::snapped))
    }

    @Test
    fun `numbers read as on the desktop`() {
        val plain = VisualFormat()
        assertEquals(
            listOf("0", "3", "0.25", "12.3", "1,235", "-1,234,567", "–"),
            listOf(0.0, 3.0, 0.25, 12.34, 1234.6, -1234567.0, Double.NaN).map(plain::format),
        )
        assertEquals("$1,200.50", VisualFormat("$", "", 2).format(1200.5))
        assertEquals("158 ms" to "8%", VisualFormat(unit = "ms").format(158.0) to VisualFormat(unit = "%").format(8.0))
    }

    @Test
    fun `colors mix and fade`() {
        val theme = { token: VisualToken -> if (token.name == "Text") 0xFF000000.toInt() else 0xFFFFFFFF.toInt() }
        assertEquals(0xFF000000.toInt(), VisualColor(VisualToken("Text")).argb(theme))
        assertEquals(0x80404040.toInt(), VisualColor(VisualToken("Text"), VisualToken("Muted"), .25f, .5f).argb(theme))
        val parsed = VisualColor.parse(WireJson.parseToJsonElement("""{"token":{"Chart":2},"mix":["Border",0.5],"alpha":0.4}"""))
        assertEquals(VisualColor(VisualToken("Chart", 2), VisualToken("Border"), .5f, .4f), parsed)
    }

    @Test
    fun `charts stand on round values`() {
        assertEquals(listOf(0.0, 50.0, 100.0, 150.0, 200.0), VisualChart.ticks(0.0, 200.0))
        assertEquals(listOf(-0.2, 0.0, 0.2, 0.4), VisualChart.ticks(-0.25, 0.5))
        val chart = (node<VisualKind.Chart>().kind as VisualKind.Chart).chart
        val plan = chart.plan(320f) { it.length * 6f }
        assertEquals(0.0 to 200.0, plan.low to plan.high)
        val bars = plan.marks.filterIsInstance<VisualChart.Mark.Bar>()
        assertEquals(8, bars.size)
        // Bars rise from the bottom of the plot and stay inside it.
        for (bar in bars) {
            assertEquals(plan.plot.y + plan.plot.height, bar.rect.y + bar.rect.height, .01f)
            assertTrue(bar.rect.x >= plan.plot.x && bar.rect.x + bar.rect.width <= plan.plot.x + plan.plot.width)
        }
        assertEquals(listOf("Mon", "Tue", "Wed", "Thu"), plan.labels.takeLast(4).map { it.text })
        assertEquals("200 ms", plan.labels[4].text)
        assertEquals(listOf(0, 1, 3), listOf(-40f, plan.plot.x + plan.plot.width * .3f, 900f).map { chart.index(plan, it, 50f) })
        assertTrue("p95, p50" in chart.summary(plan))
    }

    @Test
    fun `charts of every kind`() {
        fun chart(kind: String, rest: String) =
            VisualChart.parse(WireJson.parseToJsonElement("""{"kind":"$kind","height":100,$rest}"""))!!
        val gap = chart("Area", """"x":["a","b","c"],"series":[{"values":[1,null,3]}]""").plan(200f) { 10f }
        assertEquals(2, gap.marks.filterIsInstance<VisualChart.Mark.Dot>().size, "a gap leaves two lone samples")
        val stacked = chart("Bar", """"stacked":true,"x":["a"],"series":[{"values":[3]},{"values":[-2]},{"values":[4]}]""")
        val plan = stacked.plan(200f) { 10f }
        assertTrue(plan.low <= -2 && plan.high >= 7)
        val (first, second, third) = plan.marks.map { (it as VisualChart.Mark.Bar).rect }
        assertEquals(first.y, third.y + third.height, .01f)
        assertEquals(first.y + first.height, second.y, .01f)
        val sideways = chart("Bar", """"horizontal":true,"x":["a","b"],"series":[{"values":[1,2]}]""").plan(200f) { 10f }
        assertEquals(sideways.plot.x, (sideways.marks[0] as VisualChart.Mark.Bar).rect.x)
        val scatter = chart("Scatter", """"series":[{"points":[[1,5],[2,9]]}]""")
        val dots = scatter.plan(200f) { 10f }
        val dot = dots.marks[1] as VisualChart.Mark.Dot
        assertEquals(1, scatter.nearest(dots, dot.x + 4, dot.y)?.index)
        assertNull(chart("Line", """"series":[]""").plan(200f) { 10f }.marks.firstOrNull())
    }

    @Test
    fun `narrow columns keep their size`() {
        assertEquals(listOf(40, 60), VisualWidths.share(200, listOf(40, 60)))
        assertEquals(listOf(40, 80, 80), VisualWidths.share(200, listOf(40, 300, 500)))
    }

    @Test
    fun `rows and grids break up when they can't be read`() {
        fun child(ideal: Int, least: Int = 40, fluid: Boolean = false) = VisualRows.Child(ideal, least, fluid)
        // Words keep their width and the plot takes the rest.
        assertEquals(listOf(listOf(80, 210)), VisualRows.lines(listOf(child(80), child(0, 150, fluid = true)), 300, 10, false))
        // Two long columns share.
        assertEquals(listOf(listOf(145, 145)), VisualRows.lines(listOf(child(400), child(500)), 300, 10, false))
        // Two plots side by side would be slivers.
        val plots = List(2) { child(0, 150, fluid = true) }
        assertEquals(listOf(listOf(300), listOf(300)), VisualRows.lines(plots, 300, 10, false))
        assertEquals(listOf(listOf(195, 195)), VisualRows.lines(plots, 400, 10, false))
        assertEquals(listOf(listOf(120, 120), listOf(120)), VisualRows.lines(List(3) { child(120) }, 300, 10, wraps = true))
        val fixed = listOf(VisualRows.Child(60, 60, fluid = false, fixed = true), child(0, 0, fluid = true))
        assertEquals(listOf(listOf(60, 230)), VisualRows.lines(fixed, 300, 10, false))
        assertEquals(listOf(3, 2, 1), listOf(400, 250, 90).map { VisualRows.columns(3, 100, it, 10) })
        assertEquals(150f, node<VisualKind.Chart>().least)
    }

    @Test
    fun `finds a visual's files beside its script`() {
        assertEquals("/home/a/uploads/v_1-asset-light.png", VisualFiles.asset("/home/a/uploads/v_1-visual.luau", "light.png"))
        assertNull(VisualFiles.asset("/home/a/uploads/v_1-visual.luau", "../secret.png"))
        assertNull(VisualFiles.asset("/home/a/notes.txt", "light.png"))
    }

    @Test
    fun `pictures and pages in a reply stand by themselves`() {
        val page = "\uE200visualize\uE202{\"path\":\"/tmp/a b.html\"}\uE201"
        val blocks =
            MarkdownBlock.parse(
                "Here:\n\n![The card](/tmp/shots/card%201.png \"Card\")\n\nand ![](out/b.png), then\n\n$page\n\n" +
                    "![web](https://example.com/a_(1).png)\n\n`![no](x.png)` and [![badge](x.png)](https://example.com)\n\n" +
                    "| A |\n| --- |\n| ![cell](x.png) |\n\n```\n![code](x.png)\n```\nSee $page"
            )
        assertEquals(
            listOf("The card" to "/tmp/shots/card 1.png", "" to "out/b.png", "web" to "https://example.com/a_(1).png"),
            blocks.mapNotNull { block -> block.picture?.let { it to block.content } },
        )
        assertEquals(listOf(false, false, true), blocks.filter { it.picture != null }.map { it.isRemote })
        assertEquals(listOf("/tmp/a b.html"), blocks.filter { it.page }.map { it.content })
        assertEquals(1, MarkdownBlock.parse("\uE200visualize\uE202{\"path\":\"/tmp/a.js\"}\uE201").count { !it.page })
        assertEquals("![unfinished](/tmp/a", MarkdownBlock.parse("![unfinished](/tmp/a").single().content)
    }

    @Test
    fun `a page keeps to itself`() {
        val page = AgentPages.document("<!DOCTYPE html><title>x</title><p>Hi</p>", dark = true, styles = "p{}", charts = "/*charts*/")
        assertTrue(page.indexOf("connect-src 'none'") in 0 until page.indexOf("<p>Hi"))
        assertEquals(1, Regex("(?i)<!doctype").findAll(page).count())
        assertTrue("color-scheme: dark" in page)
        assertEquals(listOf(420, null, null, null), listOf("zuse-height:420", "My page", "zuse-height:x", null).map(AgentPages::height))
    }

    @Test
    fun `an attached picture is a picture`() {
        val content = """{"_tag":"image","path":"/u/ab12cd34-shot.png","mimeType":"image/png","name":"shot.png"}"""
        val sent = Message("m", "s", "user", WireJson.parseToJsonElement(content))
        val user = TranscriptTimeline.userText(sent)
        assertEquals("" to listOf("shot.png"), user.text to user.attachments.map { it.name })
        assertTrue(user.attachments.single().isImage)
        assertEquals("/u/ab12cd34-shot.png", TimelineAttachment.of(sent)?.id)
    }

    /** Plays the computer: every run sends the opening tree, and choosing Dark sends the dark one. */
    private inner class Computer : VisualHost {
        val calls = ArrayList<Pair<String, Map<String, JsonElement>>>()
        var opens = 0
        var open = 0
        var refuses: String? = null
        var tree = fixture.field("opened")
        private var frames = Channel<JsonElement>(8)

        fun frame(revision: Int, tree: JsonElement) =
            obj("version" to 1.json(), "lease" to "run$opens".json(), "revision" to revision.json(), "tree" to tree)

        override suspend fun open(chatId: String, visualId: String): Flow<JsonElement> = flow {
            refuses?.let { throw ClientException(it) }
            opens += 1
            open += 1
            frames = Channel(8)
            try {
                emit(frame(0, tree))
                for (next in frames) emit(next)
            } finally {
                open -= 1
            }
        }

        override suspend fun call(method: String, params: Map<String, JsonElement>): JsonElement {
            calls += method to params
            if (method == "DrawVisual")
                return obj(
                    "commands" to
                        WireJson.parseToJsonElement("""[{"Fill":{"points":[[0,0],[1,0],[1,1]],"color":{"token":"Accent","alpha":1}}}]""")
                )
            refuses?.let { throw ClientException(it) }
            delay(50)
            frames.send(frame(JsonObject(params).long("revision")!!.toInt() + 1, fixture.field("dark")))
            return JsonNull
        }
    }

    private val still: JsonElement
        get() =
            // The same tree without its canvas, which needs the computer to stay.
            JsonObject(
                mapOf(
                    "kind" to
                        obj(
                            "Stack" to
                                JsonObject(
                                    fixture.field("opened").field("kind").field("Stack").jsonObject +
                                        ("children" to
                                            JsonArray(
                                                fixture.field("opened").field("kind").field("Stack").array("children").filter {
                                                    "Canvas" !in (it.field("kind") as? JsonObject).orEmpty()
                                                }
                                            ))
                                )
                        )
                )
            )

    @Test
    fun `a visual that only shows something lets its computer go`() = runTest {
        val computer = Computer().apply { tree = still }
        val session = VisualSession(backgroundScope, "chat", "v:1")
        session.show(null)
        assertNull(session.state.value.tree)
        session.show(computer)
        runCurrent()
        assertEquals("light.png", (session.state.value.tree!!.at("/3")!!.kind as VisualKind.Image).asset)
        assertEquals(1 to 0, computer.opens to computer.open)
        // Back on screen, and connected again: it is here already.
        session.show(computer)
        session.show(null)
        assertEquals(1, computer.opens)
        // A tab starts it again, and then it stays for the next one.
        session.show(computer)
        session.use(session.state.value.tree!!.at("/2")!!, VisualArgument.Text("Dark"))
        assertTrue(session.state.value.busy)
        advanceTimeBy(100)
        assertEquals(2 to 1, computer.opens to computer.open)
        val (method, params) = computer.calls.single()
        assertEquals("ControlVisual", method)
        assertEquals("""{"kind":"text","value":"Dark"}""", params["argument"].toString())
        assertEquals("run2" to 0, JsonObject(params).text("lease") to JsonObject(params).long("revision")!!.toInt())
        assertEquals("dark.png", (session.state.value.tree!!.at("/3")!!.kind as VisualKind.Image).asset)
        assertFalse(session.state.value.busy)
        session.stop()
        runCurrent()
        assertEquals(0, computer.open)
        assertNotNull(session.state.value.tree)
    }

    @Test
    fun `a slider sends where it is once the computer is ready`() = runTest {
        val computer = Computer()
        val session = VisualSession(backgroundScope, "chat", "v:1")
        session.show(computer)
        val slider = node<VisualKind.Slider>()
        for (value in listOf(4.0, 5.0, 6.0)) session.use(slider, VisualArgument.Number(value))
        assertEquals(slider.path to 6.0, session.state.value.slider)
        runCurrent()
        advanceTimeBy(200)
        assertEquals(
            listOf(4.0, 6.0),
            computer.calls.map { (_, params) -> JsonObject(params).field("argument").number("value") },
        )
        assertNull(session.state.value.slider)
    }

    @Test
    fun `canvases draw while the visual is on screen`() = runTest {
        val computer = Computer()
        val session = VisualSession(backgroundScope, "chat", "v:1")
        session.show(computer)
        runCurrent()
        assertEquals(1, computer.open)
        val canvas = node<VisualKind.Canvas>()
        assertTrue(session.draw(canvas, 300f, null))
        assertEquals(1, session.state.value.canvases[canvas.path]!!.size)
        session.hide()
        runCurrent()
        assertEquals(0, computer.open)
        assertEquals(1, session.state.value.canvases[canvas.path]!!.size, "what it drew stays")
    }

    @Test
    fun `says why it can't show and tries again`() = runTest {
        val computer = Computer().apply { refuses = VisualSession.UPDATE }
        val session = VisualSession(backgroundScope, "chat", "v:1")
        session.show(computer)
        runCurrent()
        assertEquals(VisualSession.UPDATE, session.state.value.error)
        computer.refuses = null
        session.retry()
        runCurrent()
        assertNull(session.state.value.error)
        assertNotNull(session.state.value.tree)
        // A control whose answer is lost isn't sent twice.
        computer.refuses = "Visual response timed out."
        session.use(node<VisualKind.Button>(), VisualArgument.None)
        runCurrent()
        assertEquals("Visual response timed out.", session.state.value.error)
        assertEquals(1, computer.calls.size)
    }

    @Test
    fun `a chat full of visuals keeps few of them running`() = runTest {
        val store = VisualStore(backgroundScope)
        val computers = (0 until 6).map { Computer() }
        computers.forEachIndexed { index, computer ->
            val session = store.session("chat", "v:$index")
            session.show(computer)
            session.use(node<VisualKind.Button>(), VisualArgument.None)
            advanceTimeBy(100)
            session.hide()
        }
        store.session("chat", "v:9")
        runCurrent()
        assertEquals(1, computers.sumOf { it.open })
        assertSame(store.session("chat", "v:5"), store.session("chat", "v:5"))
    }
}
