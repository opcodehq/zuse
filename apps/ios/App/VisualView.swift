import SwiftUI
import ZuseCore

/// A visual an agent made, drawn in the reply with the device's own controls.
struct VisualMessageView: View {
  @Environment(\.chatFiles) private var files
  let visual: TimelineVisual
  @State private var seen = false
  @State private var attempt = 0

  private struct Show: Equatable {
    let seen: Bool
    let host: ObjectIdentifier?
    let attempt: Int
  }
  private var host: VisualHost? {
    #if DEBUG
      if let sample = PreviewVisuals.host { return sample }
    #endif
    return VisualStore.shared.host(for: files?.rpc)
  }

  var body: some View {
    let session = VisualStore.shared.session(
      chatID: files?.chatID ?? visual.chatID, visualID: visual.visualID)
    let host = host
    VisualContent(
      title: visual.title, session: session, script: visual.script, connected: host != nil,
      seen: seen, retry: { attempt += 1 }
    )
    .padding(.vertical, 6)
    .onSeen { seen = $0 }
    .remeasuresRow(files)
    .task(id: Show(seen: seen, host: host.map { ObjectIdentifier($0) }, attempt: attempt)) {
      if !seen {
        session.hide()
        VisualStore.shared.settle()
      } else if session.error != nil, attempt > 0 {
        await session.retry()
      } else {
        await session.show(host)
      }
    }
    .onDisappear { session.hide() }
  }
}

/// What a visual's elements need while they are drawn.
@MainActor private struct VisualScope {
  let session: VisualSession
  let script: String
  /// Its controls answer.
  let connected: Bool
  /// On screen too, so its canvases move.
  let live: Bool
  let dark: Bool

  func color(_ color: VisualColor) -> Color {
    let (red, green, blue, alpha) = color.components(theme)
    return Color(.sRGB, red: red, green: green, blue: blue, opacity: alpha)
  }
  func color(_ name: String) -> Color { color(VisualColor(VisualToken(name))) }
  func use(_ node: VisualNode, _ argument: VisualArgument) { session.use(node, argument) }

  /// The theme's colors, opaque: a visual mixes and fades them itself.
  private func theme(_ token: VisualToken) -> Int {
    switch token.name {
    case "Muted": dark ? 0xAAAAA4 : 0x686862
    case "Faint": dark ? 0x7D7D78 : 0x8F8F88
    case "Accent": dark ? 0x8CC921 : 0x476900
    case "OnAccent": dark ? 0x162204 : 0xFFFFFF
    case "Success": dark ? 0x3FB950 : 0x1F8A3B
    case "Warning": dark ? 0xE3A23C : 0xB4690E
    case "Danger": dark ? 0xFF6B5E : 0xD93B2E
    case "Border": dark ? 0x323232 : 0xDCDCD8
    case "Chart": chart(token.index)
    case "Rgb": token.index
    default: dark ? 0xEDEDEB : 0x171716
    }
  }
  private func chart(_ index: Int) -> Int {
    let colors =
      dark
      ? [0x8CC921, 0x2DD4BF, 0xFBBF24, 0xFB7185, 0xA78BFA, 0x38BDF8]
      : [0x476900, 0x0D9488, 0xD97706, 0xE11D48, 0x7C3AED, 0x0284C7]
    return colors[(index % colors.count + colors.count) % colors.count]
  }
}

private struct VisualContent: View {
  @Environment(\.colorScheme) private var colorScheme
  let title: String
  let session: VisualSession
  let script: String
  let connected: Bool
  let seen: Bool
  let retry: () -> Void
  var body: some View {
    let works = connected && session.error == nil
    VStack(alignment: .leading, spacing: 10) {
      if let tree = session.tree {
        VisualElement(
          node: tree,
          scope: VisualScope(
            session: session, script: script, connected: works, live: works && seen,
            dark: colorScheme == .dark))
      }
      if let error = session.error {
        MediaRow(
          icon: "wand.and.stars", title: title, detail: error,
          action: connected ? "Retry" : nil, tap: retry)
      } else if session.tree == nil {
        MediaRow(
          icon: "wand.and.stars", title: title,
          detail: connected ? nil : "Shown once your computer is connected", busy: connected)
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    // A row still being measured can't squeeze its words.
    .fixedSize(horizontal: false, vertical: true)
    .accessibilityElement(children: .contain)
    .accessibilityLabel(title)
  }
}

private struct VisualElement: View {
  let node: VisualNode
  let scope: VisualScope
  var body: some View {
    switch node.kind {
    case .stack(let stack): VisualStackView(node: node, stack: stack, scope: scope)
    case .grid(let columns, let gap, let children):
      VisualGridLayout(columns: columns, gap: gap, least: children.map(VisualWords.least)) {
        ForEach(children) { VisualElement(node: $0, scope: scope) }
      }
    case .text(let text): VisualTextView(text: text, scope: scope)
    case .rule: Rectangle().fill(scope.color("Border")).frame(height: 1)
    case .space(let size): Color.clear.frame(width: size, height: size)
    case .stat(let stat): VisualStatView(stat: stat, scope: scope)
    case .table(let table): VisualTableView(table: table, scope: scope)
    case .chart(let chart): VisualChartView(chart: chart, scope: scope)
    case .canvas(let canvas): VisualCanvasView(node: node, canvas: canvas, scope: scope)
    case .button(let label, let onClick, let primary):
      Button {
        scope.use(node, .none)
      } label: {
        Text(label).font(.system(size: 15, weight: .medium)).lineLimit(1)
          .foregroundStyle(primary ? AppTheme.onAccent : Color.primary)
          .padding(.horizontal, VisualWords.buttonPadding).frame(minHeight: 38)
          .background(primary ? AppTheme.accent : AppTheme.bubble, in: Capsule())
          .padding(.vertical, 3).contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .disabled(!scope.connected || onClick == nil)
      .opacity(scope.connected && onClick != nil ? 1 : 0.5)
    case .tabs(let options, let value, _):
      VisualTabsView(options: options, value: value, enabled: scope.connected) {
        scope.use(node, .text($0))
      }
    case .toggle(let label, let value, let onChange):
      HStack(spacing: VisualWords.toggleGap) {
        Toggle(label, isOn: Binding(get: { value }, set: { scope.use(node, .bool($0)) }))
          .labelsHidden().toggleStyle(.switch).tint(AppTheme.accent)
        Text(label).font(.system(size: 15)).accessibilityHidden(true)
      }
      .frame(minHeight: 44)
      .disabled(!scope.connected || onChange == nil)
    case .slider(let slider): VisualSliderView(node: node, slider: slider, scope: scope)
    case .link(let label, let url): VisualLinkView(label: label, url: url)
    case .image(let image):
      if let path = VisualFiles.asset(script: scope.script, name: image.asset) {
        InlinePicture(
          path: path, name: image.alt ?? image.asset, attached: true, tallest: image.height,
          radius: 6
        ).id(path)
      } else {
        Text("Couldn't show \(image.asset)").font(.system(size: 13)).foregroundStyle(.secondary)
      }
    case .unsupported(let name):
      MediaRow(
        icon: "wand.and.stars",
        title: name == "Scene"
          ? "3D scene" : name == "Shader" ? "Live shader" : "Part of this visual",
        detail: "Open this chat on your computer to see it.")
    }
  }
}

// MARK: - Rows, columns and grids

private struct VisualStackView: View {
  let node: VisualNode
  let stack: VisualStack
  let scope: VisualScope
  var body: some View {
    if stack.onClick == nil {
      content
    } else {
      Button {
        scope.use(node, .none)
      } label: {
        content.contentShape(Rectangle())
      }
      .buttonStyle(.plain).disabled(!scope.connected)
    }
  }
  @ViewBuilder private var content: some View {
    if stack.horizontal {
      VisualRowLayout(
        gap: stack.gap, align: stack.align, justify: stack.justify, wraps: stack.wraps,
        children: stack.children.map {
          VisualRowLayout.Child(
            width: $0.width, least: VisualWords.least($0), fluid: $0.fluid)
        }
      ) {
        ForEach(stack.children) { VisualElement(node: $0, scope: scope) }
      }
    } else {
      VStack(alignment: stack.align.horizontal, spacing: stack.gap) {
        ForEach(stack.children) { child in
          if let width = child.width {
            VisualElement(node: child, scope: scope).frame(width: width, alignment: .leading)
          } else {
            VisualElement(node: child, scope: scope)
          }
        }
      }
      .frame(
        maxWidth: .infinity,
        alignment: Alignment(horizontal: stack.align.horizontal, vertical: .top))
    }
  }
}

extension VisualAlign {
  fileprivate var horizontal: HorizontalAlignment {
    switch self {
    case .start: .leading
    case .center: .center
    case .end: .trailing
    }
  }
  /// How far along the room left over something stands.
  fileprivate var share: Double {
    switch self {
    case .start: 0
    case .center: 0.5
    case .end: 1
    }
  }
}

extension ProposedViewSize {
  /// The width on offer, when there is one.
  fileprivate var room: Double? { width.flatMap { $0.isFinite ? Double($0) : nil } }
}

extension LayoutSubview {
  fileprivate var ideal: Double { Double(sizeThatFits(.unspecified).width) }
  fileprivate func height(at width: Double) -> Double {
    Double(sizeThatFits(ProposedViewSize(width: CGFloat(width), height: nil)).height)
  }
}

/// Children side by side, on more lines when they don't fit.
private struct VisualRowLayout: Layout {
  struct Child {
    let width: Double?
    let least: Double
    let fluid: Bool
  }
  let gap: Double
  let align: VisualAlign
  let justify: String
  let wraps: Bool
  let children: [Child]

  private struct Line {
    var cells: [(index: Int, width: Double, height: Double)] = []
    var height: Double { cells.map(\.height).max() ?? 0 }
  }

  private func lines(_ available: Double, _ subviews: Subviews) -> [Line] {
    let rows = VisualRows.lines(
      zip(children, subviews).map { child, view in
        VisualRows.Child(
          ideal: child.width ?? view.ideal,
          least: child.width ?? child.least, fluid: child.fluid, fixed: child.width != nil)
      }, available: available, gap: gap, wraps: wraps)
    var index = 0
    return rows.map { widths in
      var line = Line()
      for width in widths {
        line.cells.append((index, width, subviews[index].height(at: width)))
        index += 1
      }
      return line
    }
  }

  func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
    let ideals = zip(children, subviews).map { $0.width ?? $1.ideal }
    let width = proposal.room ?? ideals.reduce(0, +) + gap * Double(max(0, subviews.count - 1))
    let lines = lines(width, subviews)
    return CGSize(
      width: width,
      height: lines.map(\.height).reduce(0, +) + gap * Double(max(0, lines.count - 1)))
  }

  func placeSubviews(
    in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) {
    let available = Double(bounds.width)
    var y = Double(bounds.minY)
    for line in lines(available, subviews) {
      let count = Double(line.cells.count)
      let spare = max(0, available - line.cells.map(\.width).reduce(0, +) - gap * (count - 1))
      let between = justify == "Between" && count > 1 ? spare / (count - 1) : 0
      let before = justify == "Center" ? spare / 2 : justify == "End" ? spare : 0
      var x = Double(bounds.minX) + before
      for cell in line.cells {
        subviews[cell.index].place(
          at: CGPoint(x: x, y: y + (line.height - cell.height) * align.share), anchor: .topLeading,
          proposal: ProposedViewSize(width: cell.width, height: nil))
        x += cell.width + gap + between
      }
      y += line.height + gap
    }
  }
}

/// Equal columns, fewer when their words don't fit.
private struct VisualGridLayout: Layout {
  let columns: Int
  let gap: Double
  let least: [Double]

  private func plan(_ available: Double, _ subviews: Subviews) -> (width: Double, rows: [[Double]])
  {
    let columns = VisualRows.columns(
      columns, least: least.max() ?? 0, available: available, gap: gap)
    let width = max(0, (available - gap * Double(columns - 1)) / Double(columns))
    let heights = subviews.map { $0.height(at: width) }
    return (
      width,
      stride(from: 0, to: heights.count, by: columns).map {
        Array(heights[$0..<min($0 + columns, heights.count)])
      }
    )
  }

  func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
    let widest = subviews.map(\.ideal).max() ?? 0
    let width = proposal.room ?? widest * Double(columns) + gap * Double(columns - 1)
    let rows = plan(width, subviews).rows
    return CGSize(
      width: width,
      height: rows.map { $0.max() ?? 0 }.reduce(0, +) + gap * Double(max(0, rows.count - 1)))
  }

  func placeSubviews(
    in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) {
    let (width, rows) = plan(Double(bounds.width), subviews)
    var y = Double(bounds.minY)
    var index = 0
    for row in rows {
      for column in row.indices {
        subviews[index].place(
          at: CGPoint(x: Double(bounds.minX) + Double(column) * (width + gap), y: y),
          anchor: .topLeading,
          proposal: ProposedViewSize(width: width, height: nil))
        index += 1
      }
      y += (row.max() ?? 0) + gap
    }
  }
}

/// How wide a visual's words are. A layout asks before its views could say: SwiftUI breaks a word
/// rather than report the width it needs.
private enum VisualWords {
  static let buttonPadding = 16.0
  static let toggleGap = 10.0
  private static let toggle = 64.0

  /// The narrowest `node` reads at.
  static func least(_ node: VisualNode) -> Double {
    if let width = node.width { return width }
    switch node.kind {
    case .stack(let stack): return stack.children.map(least).max() ?? 0
    case .grid(_, _, let children): return children.map(least).max() ?? 0
    case .text(let text):
      return text.truncates
        ? 32
        : text.spans.map { word($0.text, $0.style.size, $0.style.weight, $0.style.mono) }.max()
          ?? 0
    case .stat(let stat):
      let delta = stat.delta.map { word($0, 12) + 6 } ?? 0
      return max(word(stat.value, 21, 500) + delta, word(stat.label, 12))
    case .button(let label, _, _): return width(label, 15, 500) + buttonPadding * 2
    case .toggle(let label, _, _): return toggle + toggleGap + word(label, 15)
    case .link(let label, _): return word(label, 15)
    case .tabs: return 120
    default: return node.least
    }
  }

  private static func word(
    _ text: String, _ size: Double, _ weight: Int = 400, _ mono: Bool = false
  )
    -> Double
  {
    // A long address breaks anywhere, so it doesn't decide a row.
    min(
      180,
      text.split(whereSeparator: \.isWhitespace).map { width(String($0), size, weight, mono) }
        .max() ?? 0)
  }

  static func width(_ text: String, _ size: Double, _ weight: Int = 400, _ mono: Bool = false)
    -> Double
  {
    let weight: NativeFont.Weight =
      weight >= 700 ? .bold : weight >= 600 ? .semibold : weight >= 500 ? .medium : .regular
    let font =
      mono
      ? NativeFont.monospacedSystemFont(ofSize: size, weight: weight)
      : NativeFont.systemFont(ofSize: size, weight: weight)
    return (text as NSString).size(withAttributes: [.font: font]).width.rounded(.up)
  }
}

private func glyphWeight(_ weight: Int) -> Font.Weight {
  weight >= 700 ? .bold : weight >= 600 ? .semibold : weight >= 500 ? .medium : .regular
}

// MARK: - Words and figures

private struct VisualTextView: View {
  let text: VisualText
  let scope: VisualScope
  private var words: AttributedString {
    text.spans.reduce(into: AttributedString()) { all, span in
      var part = AttributedString(span.text)
      let font = Font.system(
        size: span.style.size, weight: glyphWeight(span.style.weight),
        design: span.style.mono ? .monospaced : .default)
      part.font = span.style.italic ? font.italic() : font
      if let color = span.style.color { part.foregroundColor = scope.color(color) }
      all.append(part)
    }
  }
  var body: some View {
    // The system's line is about 1.2 of its size; the rest of the line goes between and around.
    let spare = max(0, text.style.line - text.style.size * 1.2)
    Text(words)
      .foregroundStyle(scope.color(text.style.color ?? VisualColor(VisualToken("Text"))))
      .lineSpacing(spare).padding(.vertical, spare / 2)
      .lineLimit(text.truncates ? 1 : nil)
      .multilineTextAlignment(
        text.align == .center ? .center : text.align == .end ? .trailing : .leading
      )
      .frame(
        maxWidth: text.align == .start ? nil : .infinity,
        alignment: Alignment(horizontal: text.align.horizontal, vertical: .center))
  }
}

/// A headline figure over a short label. A tone marks the change, or the figure when nothing changed.
private struct VisualStatView: View {
  let stat: VisualStat
  let scope: VisualScope
  var body: some View {
    let tone = stat.tone.map { scope.color($0) }
    VStack(alignment: .leading, spacing: 2) {
      HStack(alignment: .firstTextBaseline, spacing: 6) {
        Text(stat.value).font(.system(size: 21, weight: .medium))
          .foregroundStyle((stat.delta == nil ? tone : nil) ?? scope.color("Text"))
        if let delta = stat.delta {
          Text(delta).font(.system(size: 12)).foregroundStyle(tone ?? scope.color("Muted"))
        }
      }
      if !stat.label.isEmpty {
        Text(stat.label).font(.system(size: 12)).foregroundStyle(scope.color("Muted"))
      }
    }
    .accessibilityElement(children: .combine)
  }
}

private struct VisualLinkView: View {
  @Environment(\.openURL) private var openURL
  let label: String
  let url: URL?
  var body: some View {
    if let url {
      Button(label) { openURL(url) }.buttonStyle(.plain)
        .font(.system(size: 15)).foregroundStyle(AppTheme.link)
        .accessibilityAddTraits(.isLink)
    } else {
      Text(label).font(.system(size: 15)).foregroundStyle(.secondary)
    }
  }
}

// MARK: - Tables

/// A bold header and hairlines between rows. One too wide for the screen scrolls sideways.
private struct VisualTableView: View {
  let table: VisualTable
  let scope: VisualScope
  private static let padding = 8.0
  var body: some View {
    let columns = table.width
    let header = table.columns.contains { !$0.label.isEmpty }
    let rows = table.rows.count + (header ? 1 : 0)
    if columns > 0, rows > 0 {
      let least = (0..<columns).map(least)
      ScrollView(.horizontal) {
        VisualTableLayout(
          least: least, fixed: (0..<columns).map { column($0)?.width != nil }, rows: rows
        ) {
          if header {
            ForEach(0..<columns, id: \.self) { index in
              cell(index) {
                Text(column(index)?.label ?? "").font(.system(size: 15, weight: .semibold))
              }
            }
          }
          ForEach(table.rows.indices, id: \.self) { row in
            ForEach(0..<columns, id: \.self) { index in
              cell(index) {
                if index < table.rows[row].count {
                  VisualElement(node: table.rows[row][index], scope: scope)
                }
              }
            }
          }
          ForEach(1..<max(rows, 1), id: \.self) { _ in
            Rectangle().fill(scope.color("Border")).accessibilityHidden(true)
          }
        }
        .containerRelativeFrame(.horizontal, alignment: .leading) { width, _ in
          max(width, CGFloat(least.reduce(0, +)))
        }
      }
      .scrollIndicators(.hidden)
      .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    }
  }
  private func column(_ index: Int) -> VisualTable.Column? {
    index < table.columns.count ? table.columns[index] : nil
  }
  private func least(_ index: Int) -> Double {
    if let width = column(index)?.width { return width + Self.padding * 2 }
    let cells = table.rows.compactMap { index < $0.count ? VisualWords.least($0[index]) : nil }
    let label = VisualWords.width(column(index)?.label ?? "", 15, 600)
    return max(cells.max() ?? 0, label) + Self.padding * 2
  }
  private func cell(_ index: Int, @ViewBuilder _ content: () -> some View) -> some View {
    // A cell with nothing in it still takes its place.
    ZStack { content() }
      .padding(Self.padding)
      .frame(
        maxWidth: .infinity,
        alignment: Alignment(
          horizontal: (column(index)?.align ?? .start).horizontal, vertical: .top))
  }
}

/// The cells row by row, then the lines between the rows.
private struct VisualTableLayout: Layout {
  let least: [Double]
  let fixed: [Bool]
  let rows: Int

  /// Equal columns, as on desktop, until a word doesn't fit in one.
  private func widths(_ available: Double) -> [Double] {
    let open = Double(fixed.filter { !$0 }.count)
    let room = available - zip(least, fixed).filter(\.1).map(\.0).reduce(0, +)
    let even = open > 0 ? room / open : 0
    if zip(least, fixed).allSatisfy({ $1 || $0 <= even }) {
      return zip(least, fixed).map { $1 ? $0 : even }
    }
    let spare = max(0, room - zip(least, fixed).filter { !$0.1 }.map(\.0).reduce(0, +))
    return zip(least, fixed).map { $1 ? $0 : $0 + spare / max(1, open) }
  }
  private func heights(_ widths: [Double], _ subviews: Subviews) -> [Double] {
    (0..<rows).map { row in
      widths.indices.map { column in
        subviews[row * widths.count + column].height(at: widths[column])
      }.max() ?? 0
    }
  }
  func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
    let widths = widths(proposal.room ?? least.reduce(0, +))
    return CGSize(
      width: widths.reduce(0, +), height: heights(widths, subviews).reduce(0, +))
  }
  func placeSubviews(
    in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) {
    let widths = widths(Double(bounds.width))
    var y = Double(bounds.minY)
    for (row, height) in heights(widths, subviews).enumerated() {
      var x = Double(bounds.minX)
      for column in widths.indices {
        subviews[row * widths.count + column].place(
          at: CGPoint(x: x, y: y), anchor: .topLeading,
          proposal: ProposedViewSize(width: widths[column], height: nil))
        x += widths[column]
      }
      if row > 0 {
        subviews[rows * widths.count + row - 1].place(
          at: CGPoint(x: Double(bounds.minX), y: y), anchor: .topLeading,
          proposal: ProposedViewSize(width: bounds.width, height: 1))
      }
      y += height
    }
  }
}

// MARK: - Controls

private struct VisualTabsView: View {
  let options: [String]
  let value: String
  let enabled: Bool
  let choose: (String) -> Void
  var body: some View {
    ScrollView(.horizontal) {
      HStack(spacing: 2) {
        ForEach(Array(options.enumerated()), id: \.offset) { _, option in
          let chosen = option == value
          Button {
            if !chosen { choose(option) }
          } label: {
            Text(option).font(.system(size: 14, weight: chosen ? .medium : .regular)).lineLimit(1)
              .foregroundStyle(chosen ? .primary : .secondary)
              .padding(.horizontal, 13).frame(height: 32)
              .background(chosen ? AppTheme.bubble : .clear, in: Capsule())
              .padding(.vertical, 6).contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityAddTraits(chosen ? .isSelected : [])
        }
      }
    }
    .scrollIndicators(.hidden)
    .scrollBounceBehavior(.basedOnSize, axes: .horizontal)
    .disabled(!enabled)
  }
}

private struct VisualSliderView: View {
  let node: VisualNode
  let slider: VisualSlider
  let scope: VisualScope
  /// Where a finger has it, ahead of the computer.
  private var value: Double {
    if let moved = scope.session.slider, moved.path == node.path { return moved.value }
    return slider.value
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 4) {
      HStack(spacing: 12) {
        Text(slider.label).foregroundStyle(.secondary)
        Spacer(minLength: 0)
        Text(slider.format.format(value)).monospacedDigit()
      }
      .font(.system(size: 13)).accessibilityHidden(true)
      Slider(
        value: Binding(
          get: { value },
          set: { moved in
            let next = slider.snapped(moved)
            if next != value { scope.use(node, .number(next)) }
          }), in: slider.min...max(slider.max, slider.min + 1e-6)
      ) {
        Text(slider.label)
      }
      .labelsHidden().tint(AppTheme.accent)
      .accessibilityValue(slider.format.format(value))
    }
    .disabled(!scope.connected || slider.onChange == nil)
  }
}

// MARK: - Charts

private struct VisualChartView: View {
  let chart: VisualChart
  let scope: VisualScope
  /// What a finger rests on, or tapped.
  @State private var index: Int?
  @State private var dot: VisualChart.Dot?
  private static let font = 11.0

  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      readout.frame(minHeight: 18, alignment: .leading)
      GeometryReader { geometry in
        let plan = chart.plan(width: geometry.size.width, line: 14) {
          VisualWords.width($0, Self.font)
        }
        Canvas { context, _ in draw(plan, context) }
          .contentShape(Rectangle())
          .gesture(
            SpatialTapGesture().onEnded { tap in
              let next = chart.index(plan, at: tap.location)
              // The same place again puts the readout away.
              index = next == index ? nil : next
              dot = chart.nearest(plan, to: tap.location)
            }
          )
          // Held first, so a swipe that starts here still scrolls the chat.
          .gesture(
            LongPressGesture(minimumDuration: 0.2)
              .sequenced(before: DragGesture(minimumDistance: 0))
              .onChanged { value in
                guard case .second(true, let drag?) = value else { return }
                index = chart.index(plan, at: drag.location)
                dot = chart.nearest(plan, to: drag.location)
              }
          )
          .accessibilityElement()
          .accessibilityLabel(chart.summary(plan))
          .accessibilityAddTraits(.isImage)
      }
      .frame(height: chart.height)
    }
    .onChange(of: chart) {
      index = nil
      dot = nil
    }
  }

  /// The names of the series, with their values where the finger is.
  private var readout: some View {
    WrappingRow(spacing: 12, trailing: false) {
      if let index, index < chart.labels.count {
        Text(chart.labels[index]).fontWeight(.semibold)
      }
      if let dot {
        let point = chart.series[dot.series].points[dot.index]
        Text("\(chart.xFormat.format(point.x)) · \(chart.format.format(point.y))")
      }
      if chart.showsLegend || index != nil {
        ForEach(Array(chart.series.enumerated()), id: \.offset) { _, series in
          HStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 2).fill(scope.color(series.color))
              .frame(width: 8, height: 8)
            if !series.name.isEmpty { Text(series.name).foregroundStyle(.secondary) }
            if let index, index < series.values.count, let value = series.values[index] {
              Text(chart.format.format(value)).monospacedDigit()
            }
          }
        }
      }
    }
    .font(.system(size: 12.5))
  }

  private func draw(_ plan: VisualChart.Plan, _ context: GraphicsContext) {
    let plot = plan.plot
    let muted = scope.color("Muted")
    for line in plan.grid {
      context.stroke(Path { $0.addLines(line) }, with: .color(scope.color("Border")), lineWidth: 1)
    }
    if let index {
      if chart.kind == .bar {
        let band = (chart.horizontal ? plot.height : plot.width) / Double(plan.count)
        let place =
          chart.horizontal
          ? CGRect(
            x: plot.minX, y: plot.minY + band * Double(index), width: plot.width, height: band)
          : CGRect(
            x: plot.minX + band * Double(index), y: plot.minY, width: band, height: plot.height)
        context.fill(Path(place), with: .color(muted.opacity(0.1)))
      } else {
        let x = chart.along(plot, index)
        let line = [CGPoint(x: x, y: plot.minY), CGPoint(x: x, y: plot.maxY)]
        context.stroke(Path { $0.addLines(line) }, with: .color(muted.opacity(0.5)), lineWidth: 1)
      }
    }
    for mark in plan.marks {
      switch mark {
      case .bar(let rect, let radius, let color):
        context.fill(
          Path(roundedRect: rect, cornerRadius: min(radius, rect.width / 2, rect.height / 2)),
          with: .color(scope.color(color)))
      case .area(let points, let color):
        context.fill(
          Path {
            $0.addLines(points)
            $0.closeSubpath()
          }, with: .color(scope.color(color).opacity(0.16)))
      case .line(let points, let color):
        context.stroke(
          Path { $0.addLines(points) }, with: .color(scope.color(color)),
          style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
      case .dot(let one):
        circle(one.at, one == dot ? one.radius + 2 : one.radius, scope.color(one.color), context)
      }
    }
    if let index, chart.kind == .line || chart.kind == .area {
      for series in chart.series where index < series.values.count {
        guard let value = series.values[index] else { continue }
        let y = plot.minY + plot.height * (1 - (value - plan.low) / (plan.high - plan.low))
        let at = CGPoint(x: chart.along(plot, index), y: y)
        circle(at, 5.5, AppTheme.surface, context)
        circle(at, 3.5, scope.color(series.color), context)
      }
    }
    for label in plan.labels {
      context.draw(
        Text(label.text).font(.system(size: Self.font)).foregroundStyle(muted), at: label.at,
        anchor: UnitPoint(x: label.align.share, y: label.middle ? 0.5 : 0))
    }
  }
  private func circle(
    _ at: CGPoint, _ radius: Double, _ color: Color, _ context: GraphicsContext
  ) {
    let rect = CGRect(x: at.x - radius, y: at.y - radius, width: radius * 2, height: radius * 2)
    context.fill(Path(ellipseIn: rect), with: .color(color))
  }
}

// MARK: - Canvases

/// A drawing the visual's script makes for this width, again as it moves or is touched.
private struct VisualCanvasView: View {
  let node: VisualNode
  let canvas: VisualCanvas
  let scope: VisualScope
  @State private var width = 0.0
  @GestureState private var finger: CGPoint?
  /// The finger for a drawing that asks on its own time.
  @State private var latest = Latest()
  @MainActor private final class Latest { var finger: CGPoint? }

  private struct Frame: Equatable {
    let drawn: Int
    let live: Bool
    let width: Double
    let finger: CGPoint?
  }

  var body: some View {
    let drawings = scope.session.canvases[node.path] ?? []
    Canvas { context, _ in
      for drawing in drawings { draw(drawing, context) }
    }
    .frame(maxWidth: .infinity).frame(height: canvas.height)
    .clipped().contentShape(Rectangle())
    .onGeometryChange(for: Double.self) {
      $0.size.width
    } action: {
      width = $0
    }
    .gesture(
      SpatialTapGesture().onEnded { tap in
        scope.use(node, .point(tap.location.x, tap.location.y))
      }, isEnabled: canvas.onClick != nil && scope.connected
    )
    // Follows the finger without taking it from the chat's scrolling.
    .simultaneousGesture(
      DragGesture(minimumDistance: 0).updating($finger) { drag, finger, _ in
        finger = drag.location
      }
    )
    .onChange(of: finger) { latest.finger = finger }
    .task(
      id: Frame(
        drawn: scope.session.drawn, live: scope.live, width: width,
        finger: canvas.animates ? nil : finger)
    ) {
      guard scope.live, width > 0 else { return }
      if canvas.animates {
        // Each frame is asked for once the last one is here, so a slow connection only slows it.
        while !Task.isCancelled,
          await scope.session.draw(
            node, width: width, pointer: latest.finger.map { ($0, down: true) })
        {
          try? await Task.sleep(for: .milliseconds(33))
        }
      } else {
        _ = await scope.session.draw(node, width: width, pointer: finger.map { ($0, down: true) })
      }
    }
  }

  private func draw(_ drawing: VisualDrawing, _ context: GraphicsContext) {
    switch drawing {
    case .fill(let points, let color):
      context.fill(
        Path {
          $0.addLines(points)
          $0.closeSubpath()
        }, with: .color(scope.color(color)))
    case .stroke(let points, let color, let closed, let width, let dash):
      context.stroke(
        Path {
          $0.addLines(points)
          if closed { $0.closeSubpath() }
        }, with: .color(scope.color(color)),
        style: StrokeStyle(lineWidth: width, dash: dash.map { [$0, $0] } ?? []))
    case .label(let label):
      context.draw(
        Text(label.text)
          .font(
            .system(
              size: label.size, weight: glyphWeight(label.weight),
              design: label.mono ? .monospaced : .default)
          )
          .foregroundStyle(scope.color(label.color)), at: label.at,
        anchor: UnitPoint(x: label.align.share, y: label.baseline.share))
    }
  }
}
