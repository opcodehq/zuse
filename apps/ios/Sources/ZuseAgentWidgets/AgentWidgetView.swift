#if canImport(SwiftUI)
  import SwiftUI
  import ZuseWidgetLook

  /// Draws a widget from the top and leaves out what there is no room for. With room to spare, the
  /// lines of a list spread out. It brings its own margins, for `Look.card` behind it.
  public struct AgentWidgetView: View {
    public enum Size: Sendable {
      /// A small Home Screen widget, up to its edges.
      case small
      case regular
      /// A card in a chat or in Settings, as tall as it needs to be.
      case card
    }

    private let widget: AgentWidget
    /// Shown next to the title: when it was last saved, so old news doesn't look new.
    private let saved: Text?
    private let size: Size
    /// Where a tap on a link or a button goes; nil is a button for the chat.
    private let destination: (URL?) -> URL?

    public init(
      _ widget: AgentWidget, saved: Text? = nil, size: Size = .regular,
      destination: @escaping (URL?) -> URL?
    ) {
      self.widget = widget
      self.saved = saved
      self.size = size
      self.destination = destination
    }

    public var body: some View {
      Group {
        if size == .small { AnyView(SmallWidget(widget: widget)) } else { AnyView(column) }
      }
      .foregroundStyle(Look.text)
    }
    private var column: some View {
      FittingStack(spacing: 7) {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
          Text(widget.title).font(.system(size: 16, weight: .semibold)).lineLimit(1)
          Spacer(minLength: 0)
          saved?.font(.system(size: 13, weight: .medium)).foregroundStyle(Look.quiet)
            .lineLimit(1).fixedSize()
        }
        .padding(.horizontal, 11).padding(.top, 8).padding(.bottom, 3)
        ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
          switch line {
          case .item(let item):
            ItemView(item: item, destination: destination).layoutValue(key: Tallest.self, value: item.tallest)
          case .entry(let entry):
            EntryView(entry: entry, destination: destination)
              .frame(
                maxWidth: .infinity, minHeight: size == .card ? 40 : 30, maxHeight: .infinity,
                alignment: .leading)
              .padding(.horizontal, 11)
              .layoutValue(key: IsEntry.self, value: true)
              .layoutValue(key: Tallest.self, value: 58)
          }
        }
      }
      .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    private enum Line {
      case item(AgentWidget.Item)
      case entry(AgentWidget.Entry)
    }
    /// A list gives up its last entries, not all of them.
    private var lines: [Line] {
      widget.items.flatMap { item -> [Line] in
        if case .list(let entries) = item { entries.map(Line.entry) } else { [.item(item)] }
      }
    }
  }

  extension AgentWidget.Tone {
    /// Of a tile that stands out: something needs a look.
    fileprivate var alert: Color? {
      switch self {
      case .neutral, .good: nil
      case .warn: Look.orange
      case .bad: Look.red
      }
    }
    fileprivate func text(_ plain: Color) -> Color { self == .good ? Look.green : alert ?? plain }
  }

  extension AgentWidget.Item {
    /// The first thing a small widget can show large.
    fileprivate var lead: AgentWidget.Item? {
      switch self {
      case .number, .gauge: self
      case .row(let items): items.lazy.compactMap(\.lead).first
      case .text, .list, .button: nil
      }
    }
    /// How far it grows where there is room to spare; 0 stays as it is.
    fileprivate var tallest: CGFloat {
      switch self {
      case .number: 90
      case .gauge: 58
      case .row(let items): items.map(\.tallest).max() ?? 0
      case .text, .list, .button: 0
      }
    }
  }

  /// A small widget is one tile: its first number or how far something is, or else its first words.
  /// It has no links, which can't be tapped there.
  private struct SmallWidget: View {
    let widget: AgentWidget

    var body: some View {
      switch widget.items.lazy.compactMap(\.lead).first {
      case .number(let value, let label, let tone):
        FillingTile(tone.alert.map { Fill(1, $0) }, axis: .vertical, radius: 0) {
          tile { words(value, label) }
        }
      case .gauge(let label, let value, let text, let tone):
        FillingTile(Fill(value, next: 0.12, tone.alert ?? Look.citron), axis: .vertical, radius: 0) {
          tile { words("\(Int((value * 100).rounded()))%", text.hasSuffix("%") ? label : text) }
        }
      default:
        FillingTile(nil, radius: 0) {
          tile {
            ForEach(Array(texts.prefix(3).enumerated()), id: \.offset) { index, text in
              Text(text).font(.system(size: index == 0 ? 20 : 14, weight: index == 0 ? .semibold : .regular))
                .lineLimit(index == 0 ? 3 : 1)
            }
          }
        }
      }
    }
    private var texts: [String] {
      widget.items.flatMap { item -> [String] in
        switch item {
        case .text(let text, _, _): [text]
        case .list(let entries): entries.map(\.text)
        default: []
        }
      }
    }
    private func tile(@ViewBuilder _ content: () -> some View) -> some View {
      VStack(alignment: .leading, spacing: 3) {
        Text(widget.title).font(.system(size: 14, weight: .semibold)).lineLimit(2).keepsClear()
        Spacer(minLength: 4)
        content()
      }
      .padding(16)
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
    }
    @ViewBuilder private func words(_ value: String, _ label: String) -> some View {
      Text(value).font(.system(size: 56, weight: .semibold)).tracking(-2.5).monospacedDigit()
        .lineLimit(1).minimumScaleFactor(0.45).keepsClear()
      Text(label).font(.system(size: 13, weight: .semibold)).lineLimit(1).keepsClear()
    }
  }

  private struct ItemView: View {
    let item: AgentWidget.Item
    let destination: (URL?) -> URL?

    var body: some View {
      switch item {
      case .text(let text, let style, let tone):
        Text(text)
          .font(
            style == .title
              ? .system(size: 20, weight: .semibold)
              : .system(size: style == .caption ? 12 : 15, weight: .medium)
          )
          .foregroundStyle(tone.text(style == .caption ? Look.quiet : Look.text))
          .lineLimit(3)
          .fixedSize(horizontal: false, vertical: true)
          .frame(maxWidth: .infinity, alignment: .leading)
          .padding(.horizontal, 11).padding(.vertical, 2)
      case .number(let value, let label, let tone):
        FillingTile(tone.alert.map { Fill(1, $0) }) {
          VStack(alignment: .leading, spacing: 0) {
            Text(value).font(.system(size: 30, weight: .semibold)).tracking(-1.2).monospacedDigit()
            Text(label).font(.system(size: 12, weight: .medium))
              .foregroundStyle(tone.alert == nil ? Look.quiet : Look.ink)
          }
          .lineLimit(1).minimumScaleFactor(0.6)
          .padding(.horizontal, 13).padding(.vertical, 9)
          .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .ignore).accessibilityLabel("\(value) \(label)")
      case .gauge(let label, let value, let text, let tone):
        FillingTile(Fill(value, next: value < 1 ? 0.12 : 0, tone.alert ?? Look.citron)) {
          HStack(spacing: 8) {
            Text(label).font(.system(size: 15, weight: .semibold)).keepsClear()
            Spacer(minLength: 0)
            Text(text).font(.system(size: 13, weight: .semibold)).monospacedDigit().fixedSize()
              .keepsClear()
          }
          .lineLimit(1).padding(.horizontal, 13).frame(minHeight: 42, maxHeight: .infinity)
        }
        .accessibilityElement()
        .accessibilityLabel(label).accessibilityValue(text)
      case .button(let label, let link):
        if let url = destination(link) {
          Link(destination: url) { button(label) }.buttonStyle(.plain)
        } else {
          button(label)
        }
      case .row(let items):
        HStack(spacing: 6) {
          ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            AnyView(ItemView(item: item, destination: destination))
              .frame(maxWidth: .infinity, alignment: .leading)
          }
        }
      // Its entries are lines of the widget, and a row holds no list.
      case .list: EmptyView()
      }
    }
    private func button(_ label: String) -> some View {
      FillingTile(nil) {
        HStack(spacing: 8) {
          Text(label).lineLimit(1)
          Spacer(minLength: 0)
          Image(systemName: "arrow.up.right").imageScale(.small).accessibilityHidden(true)
        }
        .font(.system(size: 14, weight: .semibold))
        .padding(.horizontal, 13).frame(height: 40)
      }
      .contentShape(Rectangle())
    }
  }

  private struct EntryView: View {
    let entry: AgentWidget.Entry
    let destination: (URL?) -> URL?

    var body: some View {
      if let link = entry.link, let url = destination(link) {
        Link(destination: url) { row }.buttonStyle(.plain)
      } else {
        row
      }
    }
    private var row: some View {
      HStack(spacing: 10) {
        if let done = entry.done {
          StepMark(done ? .done : .ahead).accessibilityLabel(done ? "Done" : "Not done")
        }
        Text(entry.text).font(.system(size: 15, weight: .medium))
          .foregroundStyle(
            entry.done == true
              ? Look.quiet : entry.detail == nil ? entry.tone.text(Look.text) : Look.text)
        Spacer(minLength: 0)
        if let detail = entry.detail {
          Text(detail).font(.system(size: 13, weight: .medium))
            .foregroundStyle(entry.tone.text(Look.quiet)).layoutPriority(1)
        }
      }
      .lineLimit(1)
      .contentShape(Rectangle())
      .accessibilityElement(children: .combine)
    }
  }

  private struct IsEntry: LayoutValueKey { static let defaultValue = false }
  private struct Tallest: LayoutValueKey { static let defaultValue: CGFloat = 0 }

  /// A column that shows only the subviews that fit whole. The first one that doesn't ends it.
  private struct FittingStack: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
      let natural = subviews.map { $0.sizeThatFits(.init(width: proposal.width, height: nil)) }
      let height = natural.indices.map { natural[$0].height + gap(before: $0, in: subviews) }.reduce(0, +)
      return CGSize(
        width: proposal.width ?? natural.map(\.width).max() ?? 0,
        height: proposal.height.map { $0.isFinite ? $0 : height } ?? height)
    }

    func placeSubviews(
      in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
      var heights = subviews.map {
        $0.sizeThatFits(.init(width: bounds.width, height: nil)).height
      }
      var shown = 0
      var used: CGFloat = 0
      for index in subviews.indices {
        let next = heights[index] + gap(before: index, in: subviews)
        guard used + next <= bounds.height + 0.5 else { break }
        used += next
        shown += 1
      }
      // One line of a longer list looks like all of it.
      if shown < subviews.count, shown > 1, subviews[shown][IsEntry.self],
        subviews[shown - 1][IsEntry.self], !subviews[shown - 2][IsEntry.self]
      {
        shown -= 1
        used -= heights[shown] + gap(before: shown, in: subviews)
      }
      // Room to spare goes to the lines of a list, or to tiles where there is none.
      let entries = subviews.indices.prefix(shown).filter { subviews[$0][IsEntry.self] }
      let growing =
        entries.isEmpty
        ? subviews.indices.prefix(shown).filter { subviews[$0][Tallest.self] > 0 } : entries
      let spare = max(0, bounds.height - used) / CGFloat(max(growing.count, 1))
      for index in growing {
        heights[index] += min(spare, max(0, subviews[index][Tallest.self] - heights[index]))
      }
      var top = bounds.minY
      for (index, subview) in subviews.enumerated() {
        guard index < shown else {
          subview.place(at: CGPoint(x: bounds.minX, y: bounds.maxY + 10_000), proposal: .zero)
          continue
        }
        top += gap(before: index, in: subviews)
        subview.place(
          at: CGPoint(x: bounds.minX, y: top),
          proposal: .init(width: bounds.width, height: heights[index]))
        top += heights[index]
      }
    }

    private func gap(before index: Int, in subviews: Subviews) -> CGFloat {
      guard index > 0 else { return 0 }
      return subviews[index][IsEntry.self] && subviews[index - 1][IsEntry.self] ? 0 : spacing
    }
  }
#endif
