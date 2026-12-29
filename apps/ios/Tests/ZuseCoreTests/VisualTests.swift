import Foundation
import Testing

@testable import ZuseCore

private func json(_ text: String) -> JSONValue {
  (try? JSONDecoder().decode(JSONValue.self, from: Data(text.utf8))) ?? .null
}

/// What a computer sends for `every-element.luau`; a Rust test keeps it so.
private let fixture = (try? contractFixture("../visuals/every-element")) ?? .null

@MainActor @Suite struct VisualTests {
  private let opened = VisualNode(fixture["opened"])!

  private func node(_ test: (VisualKind) -> Bool) -> VisualNode {
    var found: VisualNode?
    _ = opened.any { node in
      if test(node.kind) { found = node }
      return found != nil
    }
    return found!
  }
  private var slider: VisualNode { node { if case .slider = $0 { true } else { false } } }
  private var canvas: VisualNode { node { if case .canvas = $0 { true } else { false } } }
  private var button: VisualNode { node { if case .button = $0 { true } else { false } } }
  private var tabs: VisualNode { node { if case .tabs = $0 { true } else { false } } }
  private func asset(_ tree: VisualNode?) -> String? {
    if case .image(let image) = tree?.at("/3")?.kind { image.asset } else { nil }
  }

  @Test func readsEveryElementAComputerSends() {
    #expect(!opened.any { if case .unsupported = $0.kind { true } else { false } })
    guard case .text(let text) = opened.children[1].kind else { return #expect(Bool(false)) }
    #expect(text.spans.map(\.text).joined() == "Before and after")
    #expect(text.spans[0].style.color == VisualColor(VisualToken("Muted")))
    #expect(text.spans[1].style.weight == 700)
    #expect(text.spans[1].style.color == VisualColor(VisualToken("Accent")))
    #expect(tabs.kind == .tabs(options: ["Light", "Dark"], value: "Light", onChange: 0))
    #expect(
      opened.at("/3")?.kind
        == .image(VisualImage(asset: "light.png", alt: "The card in Light", height: 320)))
    let table = node { if case .table = $0 { true } else { false } }
    #expect(table.children[1].path == table.path + "/0/1")
    guard case .text(let cell) = table.children[1].kind else { return #expect(Bool(false)) }
    #expect(cell.spans.map(\.text) == ["182"])
    // Every node is found again by its path.
    _ = opened.any { node in
      #expect(opened.at(node.path) == node)
      return false
    }
    #expect(opened.at("/99") == nil)
    #expect(VisualNode(json(#"{"kind":{"Scene":{"height":10}}}"#))?.kind == .unsupported("Scene"))
    #expect(
      VisualNode(json(#"{"kind":{"Link":{"label":"x","url":"javascript:alert(1)"}}}"#))?.kind
        == .link(label: "x", url: nil))
  }

  @Test func controlsTakeOnlyWhatTheyOffer() {
    #expect(tabs.handler(.text("Dark")) == 0)
    #expect(tabs.handler(.text("Sepia")) == nil)
    #expect(slider.handler(.number(7)) == 1)
    #expect(slider.handler(.number(8)) == nil)
    #expect(button.handler(.bool(true)) == nil)
    guard case .slider(let control) = slider.kind else { return #expect(Bool(false)) }
    #expect([-3, 4.4, 90].map(control.snapped) == [1, 4, 7])
  }

  @Test func numbersAndColorsReadAsOnTheDesktop() {
    #expect(
      [0, 3, 0.25, 12.34, 1234.6, -1_234_567, Double.nan].map(VisualFormat().format)
        == ["0", "3", "0.25", "12.3", "1,235", "-1,234,567", "–"])
    #expect(VisualFormat(prefix: "$", decimals: 2).format(1200.5) == "$1,200.50")
    #expect(VisualFormat(unit: "ms").format(158) == "158 ms")
    #expect(VisualFormat(unit: "%").format(8) == "8%")
    let mixed = VisualColor(VisualToken("Text"), mix: VisualToken("Muted"), amount: 0.5, alpha: 0.4)
      .components { $0.name == "Text" ? 0 : 0xFFFFFF }
    #expect(mixed == (0.5, 0.5, 0.5, 0.4))
    #expect(
      VisualColor(json(#"{"token":{"Chart":2},"mix":["Border",0.5],"alpha":0.4}"#))
        == VisualColor(
          VisualToken("Chart", 2), mix: VisualToken("Border"), amount: 0.5, alpha: 0.4))
  }

  @Test func chartsStandOnRoundValues() {
    #expect(VisualChart.ticks(0, 200) == [0, 50, 100, 150, 200])
    #expect(VisualChart.ticks(-0.25, 0.5) == [-0.2, 0, 0.2, 0.4])
    guard case .chart(let chart) = node({ if case .chart = $0 { true } else { false } }).kind
    else { return #expect(Bool(false)) }
    let plan = chart.plan(width: 320) { Double($0.count) * 6 }
    #expect(plan.low == 0 && plan.high == 200)
    let bars = plan.marks.compactMap { if case .bar(let rect, _, _) = $0 { rect } else { nil } }
    #expect(bars.count == 8)
    // Bars rise from the bottom of the plot and stay inside it.
    for bar in bars {
      #expect(abs(bar.maxY - plan.plot.maxY) < 0.01)
      #expect(bar.minX >= plan.plot.minX && bar.maxX <= plan.plot.maxX)
    }
    #expect(plan.labels.suffix(4).map(\.text) == ["Mon", "Tue", "Wed", "Thu"])
    #expect(plan.labels[4].text == "200 ms")
    let touches = [-40, plan.plot.minX + plan.plot.width * 0.3, 900]
    #expect(touches.map { chart.index(plan, at: CGPoint(x: $0, y: 50)) } == [0, 1, 3])
    #expect(chart.summary(plan).contains("p95, p50"))
  }

  @Test func chartsOfEveryKind() {
    func chart(_ kind: String, _ rest: String) -> VisualChart {
      VisualChart(json(#"{"kind":"\#(kind)","height":100,\#(rest)}"#))!
    }
    func rects(_ plan: VisualChart.Plan) -> [CGRect] {
      plan.marks.compactMap { if case .bar(let rect, _, _) = $0 { rect } else { nil } }
    }
    let gap = chart("Area", #""x":["a","b","c"],"series":[{"values":[1,null,3]}]"#)
      .plan(width: 200) { _ in 10 }
    // A gap leaves two lone samples.
    #expect(gap.marks.count == 2)
    let stacked = chart(
      "Bar", #""stacked":true,"x":["a"],"series":[{"values":[3]},{"values":[-2]},{"values":[4]}]"#
    ).plan(width: 200) { _ in 10 }
    let columns = rects(stacked)
    #expect(stacked.low <= -2 && stacked.high >= 7)
    #expect(abs(columns[0].minY - columns[2].maxY) < 0.01)
    #expect(abs(columns[0].maxY - columns[1].minY) < 0.01)
    let sideways = chart("Bar", #""horizontal":true,"x":["a","b"],"series":[{"values":[1,2]}]"#)
      .plan(width: 200) { _ in 10 }
    #expect(rects(sideways)[0].minX == sideways.plot.minX)
    let scatter = chart("Scatter", #""series":[{"points":[[1,5],[2,9]]}]"#)
    let dots = scatter.plan(width: 200) { _ in 10 }
    guard case .dot(let dot) = dots.marks[1] else { return #expect(Bool(false)) }
    #expect(scatter.nearest(dots, to: CGPoint(x: dot.at.x + 4, y: dot.at.y))?.index == 1)
    #expect(chart("Line", #""series":[]"#).plan(width: 200) { _ in 10 }.marks.isEmpty)
  }

  @Test func rowsAndGridsBreakUpWhenTheyCantBeRead() {
    func child(_ ideal: Double, _ least: Double = 40, fluid: Bool = false) -> VisualRows.Child {
      VisualRows.Child(ideal: ideal, least: least, fluid: fluid)
    }
    func lines(_ children: [VisualRows.Child], _ width: Double = 300, wraps: Bool = false)
      -> [[Double]]
    { VisualRows.lines(children, available: width, gap: 10, wraps: wraps) }
    // Words keep their width and the plot takes the rest.
    #expect(lines([child(80), child(0, 150, fluid: true)]) == [[80, 210]])
    // Two long columns share.
    #expect(lines([child(400), child(500)]) == [[145, 145]])
    // Two plots side by side would be slivers.
    let plots = [child(0, 150, fluid: true), child(0, 150, fluid: true)]
    #expect(lines(plots) == [[300], [300]])
    #expect(lines(plots, 400) == [[195, 195]])
    #expect(lines([child(120), child(120), child(120)], wraps: true) == [[120, 120], [120]])
    let fixed = VisualRows.Child(ideal: 60, least: 60, fluid: false, fixed: true)
    #expect(lines([fixed, child(0, 0, fluid: true)]) == [[60, 230]])
    #expect(
      [400, 250, 90].map { VisualRows.columns(3, least: 100, available: $0, gap: 10) } == [3, 2, 1])
    #expect(VisualRows.share(200, [40, 300, 500]) == [40, 80, 80])
  }

  @Test func findsAVisualsFilesBesideItsScript() {
    let script = "/home/a/uploads/v_1-visual.luau"
    #expect(
      VisualFiles.asset(script: script, name: "light.png") == "/home/a/uploads/v_1-asset-light.png")
    #expect(VisualFiles.asset(script: script, name: "../secret.png") == nil)
    #expect(VisualFiles.asset(script: "/home/a/notes.txt", name: "light.png") == nil)
  }

  @Test func picturesAndPagesInAReplyStandByThemselves() {
    let page = "\u{E200}visualize\u{E202}{\"path\":\"/tmp/a b.html\"}\u{E201}"
    let blocks = MarkdownBlock.parse(
      "Here:\n\n![The card](/tmp/shots/card%201.png \"Card\")\n\nand ![](out/b.png), then\n\n\(page)\n\n"
        + "![web](https://example.com/a_(1).png)\n\n`![no](x.png)` and [![badge](x.png)](https://example.com)\n\n"
        + "| A |\n| --- |\n| ![cell](x.png) |\n\n```\n![code](x.png)\n```\nSee \(page)")
    let pictures = blocks.compactMap { block -> [String]? in
      if case .picture(let name) = block.kind { [name, block.content] } else { nil }
    }
    #expect(
      pictures == [
        ["The card", "/tmp/shots/card 1.png"], ["", "out/b.png"],
        ["web", "https://example.com/a_(1).png"],
      ])
    #expect(blocks.filter(\.isRemote).count == 1)
    #expect(blocks.filter { $0.kind == .page }.map(\.content) == ["/tmp/a b.html"])
    #expect(MarkdownBlock.parse("![unfinished](/tmp/a").map(\.kind) == [.text])
  }

  @Test func aPageKeepsToItself() throws {
    let page = AgentPages.document(
      "<!DOCTYPE html><title>x</title><p>Hi</p>", dark: true, styles: "p{}", charts: "/**/")
    let policy = try #require(page.range(of: "connect-src 'none'"))
    let body = try #require(page.range(of: "<p>Hi"))
    #expect(policy.lowerBound < body.lowerBound)
    #expect(page.lowercased().components(separatedBy: "<!doctype").count == 2)
    #expect(page.contains("color-scheme: dark"))
    #expect(
      ["zuse-height:420", "My page", "zuse-height:x", nil].map(AgentPages.height(title:))
        == [420, nil, nil, nil])
  }

  @Test func whatTheAgentShowsStandsWhereItCame() throws {
    func items(_ parts: [String], status: String) throws -> [TimelineItem] {
      var fold = CanonicalTranscript()
      try fold.apply(
        json(
          #"{"reset":[{"id":"e","role":"assistant","status":"\#(status)","createdAt":1,"parts":[\#(parts.joined(separator: ","))]}]}"#
        ))
      return ChatTimeline.project(fold.messages(sessionID: "c"))
    }
    let parts = [
      #"{"id":"t1","kind":"text","text":"The cards:"}"#,
      #"{"id":"v","kind":"visual","visualId":"v:1","path":"/u/v-visual.luau","title":"Cards"}"#,
      #"{"id":"i1","kind":"image","path":"/u/a.png","name":"a.png","mimeType":"image/png"}"#,
      #"{"id":"i2","kind":"image","path":"/u/b.png","name":"b.png","mimeType":"image/png"}"#,
    ]
    let live = try items(parts, status: "streaming")
    guard live.count == 4, case .reply(let reply) = live[0], case .visual(let visual) = live[1],
      case .images(_, let pictures, _) = live[2], case .waiting = live[3]
    else { return #expect(Bool(false), "\(live.map(\.id))") }
    #expect(!reply.streaming)
    #expect(visual.title == "Cards" && visual.script == "/u/v-visual.luau" && visual.chatID == "c")
    #expect(pictures.map(\.name) == ["a.png", "b.png"])
    let done = try items(
      parts + [#"{"id":"t2","kind":"text","text":"Pick one."}"#], status: "completed")
    #expect(done.prefix(4).map(\.id).last?.hasSuffix(":reply") == true)
  }

  // MARK: Sessions

  /// Plays the computer: every run sends the opening tree, and choosing Dark sends the dark one.
  private final class Computer: VisualHost {
    var calls: [(method: String, params: [String: JSONValue])] = []
    var opens = 0
    var open = 0
    var refuses: String?
    var tree = fixture["opened"]
    private var frames: AsyncThrowingStream<JSONValue, Error>.Continuation?

    private func frame(_ revision: Int, _ tree: JSONValue) -> JSONValue {
      .object([
        "version": .number(1), "lease": .string("run\(opens)"),
        "revision": .number(Double(revision)), "tree": tree,
      ])
    }
    func open(chatID: String, visualID: String) async throws
      -> AsyncThrowingStream<JSONValue, Error>
    {
      if let refuses { throw ClientError(refuses) }
      opens += 1
      open += 1
      let (stream, frames) = AsyncThrowingStream<JSONValue, Error>.makeStream()
      self.frames = frames
      frames.onTermination = { _ in Task { @MainActor in self.open -= 1 } }
      frames.yield(frame(0, tree))
      return stream
    }
    func call(_ method: String, _ params: [String: JSONValue]) async throws -> JSONValue {
      calls.append((method, params))
      if method == "DrawVisual" {
        return json(
          #"{"commands":[{"Fill":{"points":[[0,0],[1,0],[1,1]],"color":{"token":"Accent","alpha":1}}}]}"#
        )
      }
      if let refuses { throw ClientError(refuses) }
      let revision = params["revision"]?.int ?? 0
      Task {
        try? await Task.sleep(for: .milliseconds(30))
        frames?.yield(frame(revision + 1, fixture["dark"]))
      }
      return .null
    }
  }

  /// The opening tree without its canvas, which needs the computer to stay.
  private var still: JSONValue {
    let stack = fixture["opened"]["kind"]["Stack"]
    let children = stack["children"].array.filter { $0["kind"]["Canvas"] == .null }
    return .object([
      "kind": .object(["Stack": stack.setting("children", to: .array(children))])
    ])
  }

  private func until(_ test: () -> Bool) async {
    for _ in 0..<300 where !test() { try? await Task.sleep(for: .milliseconds(5)) }
    #expect(test())
  }

  @Test func aVisualThatOnlyShowsSomethingLetsItsComputerGo() async {
    let computer = Computer()
    computer.tree = still
    let session = VisualSession(chatID: "chat", visualID: "v:1")
    await session.show(nil)
    #expect(session.tree == nil)
    await session.show(computer)
    #expect(asset(session.tree) == "light.png")
    await until { computer.open == 0 }
    #expect(computer.opens == 1)
    // Back on screen, and connected again: it is here already.
    await session.show(computer)
    await session.show(nil)
    #expect(computer.opens == 1)
    // A tab starts it again, and then it stays for the next one.
    await session.show(computer)
    session.use(session.tree!.at("/2")!, .text("Dark"))
    #expect(session.busy)
    await until { !session.busy }
    #expect(computer.opens == 2 && computer.open == 1)
    #expect(computer.calls.map(\.method) == ["ControlVisual"])
    let params = computer.calls[0].params
    #expect(params["argument"] == json(#"{"kind":"text","value":"Dark"}"#))
    #expect(params["lease"] == .string("run2") && params["revision"] == .number(0))
    #expect(asset(session.tree) == "dark.png")
    session.stop()
    await until { computer.open == 0 }
    #expect(session.tree != nil)
  }

  @Test func aSliderSendsWhereItIsOnceTheComputerIsReady() async {
    let computer = Computer()
    let session = VisualSession(chatID: "chat", visualID: "v:1")
    await session.show(computer)
    for value in [4.0, 5, 6] { session.use(slider, .number(value)) }
    #expect(session.slider?.value == 6)
    await until { session.slider == nil }
    #expect(computer.calls.map { $0.params["argument"]?["value"] } == [.number(4), .number(6)])
  }

  @Test func canvasesDrawWhileTheVisualIsOnScreen() async {
    let computer = Computer()
    let session = VisualSession(chatID: "chat", visualID: "v:1")
    await session.show(computer)
    #expect(computer.open == 1)
    #expect(await session.draw(canvas, width: 300, pointer: nil))
    #expect(session.canvases[canvas.path]?.count == 1)
    session.hide()
    await until { computer.open == 0 }
    #expect(session.canvases[canvas.path]?.count == 1, "what it drew stays")
  }

  @Test func saysWhyItCantShowAndTriesAgain() async {
    let computer = Computer()
    computer.refuses = VisualSession.update
    let session = VisualSession(chatID: "chat", visualID: "v:1")
    await session.show(computer)
    #expect(session.error == VisualSession.update)
    computer.refuses = nil
    await session.retry()
    #expect(session.error == nil && session.tree != nil)
    // A control whose answer is lost isn't sent twice.
    computer.refuses = "Visual response timed out."
    session.use(button, .none)
    await until { session.error != nil }
    #expect(session.error == "Visual response timed out.")
    #expect(computer.calls.count == 1)
  }

  @Test func aChatFullOfVisualsKeepsFewOfThemRunning() async {
    let store = VisualStore()
    let computers = (0..<4).map { _ in Computer() }
    for (index, computer) in computers.enumerated() {
      let session = store.session(chatID: "chat", visualID: "v:\(index)")
      await session.show(computer)
      session.use(button, .none)
      await until { !session.busy }
      session.hide()
    }
    store.settle()
    await until { computers.map(\.open).reduce(0, +) == 1 }
    #expect(
      store.session(chatID: "chat", visualID: "v:3")
        === store.session(chatID: "chat", visualID: "v:3"))
  }
}
