#if canImport(SwiftUI)
  import SwiftUI

  /// Draws a widget from the top and leaves out what there is no room for. With room to spare, the
  /// lines of a list spread out.
  public struct AgentWidgetView: View {
    public enum Size: Sendable {
      /// A small Home Screen widget: the lead only, and no links, which can't be tapped there.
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
      FittingStack(spacing: size == .card ? 16 : 13) {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
          Text(widget.title).font(.footnote.weight(.semibold)).lineLimit(1)
          Spacer(minLength: 0)
          saved?.font(.caption).foregroundStyle(.secondary).lineLimit(1).fixedSize()
        }
        ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
          switch line {
          case .item(.button(let label, let link)):
            Ruled(height: rowHeight) {
              ButtonView(label: label, destination: destination(link))
            }
          case .item(let item): ItemView(item: item, size: size, destination: destination)
          case .entry(let entry):
            Ruled(height: rowHeight) { EntryView(entry: entry, destination: destination) }
          }
        }
      }
      .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    private var rowHeight: CGFloat { size == .card ? 44 : 34 }

    private enum Line {
      case item(AgentWidget.Item)
      case entry(AgentWidget.Entry)
    }
    /// A list gives up its last entries, not all of them.
    private var lines: [Line] {
      widget.items.flatMap { item -> [Line] in
        switch item {
        case .list(let entries): entries.map(Line.entry)
        case .button where size == .small: []
        case .row(let items) where size == .small: items.prefix(1).map(Line.item)
        default: [.item(item)]
        }
      }
    }
  }

  extension AgentWidget.Tone {
    fileprivate func color(_ plain: Color) -> Color {
      switch self {
      case .neutral: plain
      case .good: .green
      case .warn: .orange
      case .bad: .red
      }
    }
    /// Color is for what needs a look; that something is fine can stay quiet.
    fileprivate var needsLook: Bool { self == .warn || self == .bad }
  }

  /// A line of a list, with a hairline above it.
  private struct Ruled<Content: View>: View {
    let height: CGFloat
    @ViewBuilder let content: Content
    var body: some View {
      content
        .frame(maxWidth: .infinity, minHeight: height, maxHeight: .infinity, alignment: .leading)
        .overlay(alignment: .top) { Color.primary.opacity(0.1).frame(height: 0.5) }
        .layoutValue(key: IsRuled.self, value: true)
    }
  }

  private struct ItemView: View {
    let item: AgentWidget.Item
    let size: AgentWidgetView.Size
    let destination: (URL?) -> URL?

    var body: some View {
      switch item {
      case .text(let text, let style, let tone):
        Text(text)
          .font(style == .title ? .title3.weight(.semibold) : style == .caption ? .caption : .subheadline)
          .foregroundStyle(tone.color(style == .caption ? .secondary : .primary))
          .lineLimit(3)
          .fixedSize(horizontal: false, vertical: true)
      case .number(let value, let label, let tone):
        VStack(alignment: .leading, spacing: 1) {
          Text(value).font(size == .small ? .system(size: 50, weight: .semibold) : .largeTitle.weight(.semibold))
            .monospacedDigit().tracking(-0.8)
            .foregroundStyle(tone.color(.primary))
          Text(label).font(.caption).foregroundStyle(.secondary)
        }
        .lineLimit(1).minimumScaleFactor(0.6)
        .accessibilityElement(children: .combine)
      case .gauge(let label, let value, let text, let tone):
        VStack(spacing: 8) {
          HStack(spacing: 8) {
            Text(label).lineLimit(1)
            Spacer(minLength: 0)
            Text(text).monospacedDigit().foregroundStyle(.secondary).fixedSize()
          }
          .font(.footnote)
          Capsule().fill(Color.primary.opacity(0.08)).frame(height: 6)
            .overlay(alignment: .leading) {
              GeometryReader { bar in
                Capsule().fill(tone.needsLook ? tone.color(.primary) : .primary)
                  .frame(width: bar.size.width * value)
              }
            }
        }
        .accessibilityElement()
        .accessibilityLabel(label).accessibilityValue(text)
      case .button(let label, let link): ButtonView(label: label, destination: destination(link))
      case .row(let items):
        HStack(alignment: .top, spacing: 12) {
          ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            AnyView(ItemView(item: item, size: size, destination: destination))
              .frame(maxWidth: .infinity, alignment: .leading)
          }
        }
      // Its entries are lines of the widget, and a row holds no list.
      case .list: EmptyView()
      }
    }
  }

  private struct ButtonView: View {
    let label: String
    let destination: URL?
    var body: some View {
      if let destination { Link(destination: destination) { title } } else { title }
    }
    private var title: some View {
      HStack(spacing: 8) {
        Text(label).lineLimit(1)
        Spacer(minLength: 0)
        Image(systemName: "chevron.right").imageScale(.small).accessibilityHidden(true)
      }
      .font(.footnote.weight(.medium)).foregroundStyle(Color.secondary)
      .contentShape(Rectangle())
    }
  }

  private struct EntryView: View {
    let entry: AgentWidget.Entry
    let destination: (URL?) -> URL?

    var body: some View {
      if let link = entry.link, let url = destination(link) {
        Link(destination: url) { row }
      } else {
        row
      }
    }
    private var row: some View {
      HStack(spacing: 10) {
        if let done = entry.done {
          Image(systemName: done ? "checkmark.circle.fill" : "circle")
            .foregroundStyle(Color.secondary)
            .accessibilityLabel(done ? "Done" : "Not done")
        }
        Text(entry.text).strikethrough(entry.done == true)
          .foregroundStyle(
            entry.done == true
              ? Color.secondary : entry.detail == nil && entry.tone.needsLook ? entry.tone.color(.primary) : .primary)
        Spacer(minLength: 0)
        if let detail = entry.detail {
          Text(detail).font(.footnote)
            .foregroundStyle(entry.tone.needsLook ? entry.tone.color(.secondary) : .secondary)
        }
      }
      .font(.subheadline).lineLimit(1)
      .contentShape(Rectangle())
      .accessibilityElement(children: .combine)
    }
  }

  private struct IsRuled: LayoutValueKey { static let defaultValue = false }

  /// A column that shows only the subviews that fit whole. The first one that doesn't ends it.
  private struct FittingStack: Layout {
    let spacing: CGFloat
    /// A line of a list grows no taller than this.
    private let tallest: CGFloat = 58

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
      if shown < subviews.count, shown > 1, subviews[shown][IsRuled.self],
        subviews[shown - 1][IsRuled.self], !subviews[shown - 2][IsRuled.self]
      {
        shown -= 1
        used -= heights[shown] + gap(before: shown, in: subviews)
      }
      var spare = max(0, bounds.height - used)
      let ruled = subviews.indices.prefix(shown).filter { subviews[$0][IsRuled.self] }
      for index in ruled {
        let more = min(spare / CGFloat(ruled.count), max(0, tallest - heights[index]))
        heights[index] += more
      }
      // Without a list, what the widget says sits at its foot, under the title.
      if !ruled.isEmpty { spare = 0 }
      var top = bounds.minY
      for (index, subview) in subviews.enumerated() {
        guard index < shown else {
          subview.place(at: CGPoint(x: bounds.minX, y: bounds.maxY + 10_000), proposal: .zero)
          continue
        }
        top += gap(before: index, in: subviews) + (index == 1 ? spare : 0)
        subview.place(
          at: CGPoint(x: bounds.minX, y: top),
          proposal: .init(width: bounds.width, height: heights[index]))
        top += heights[index]
      }
    }

    private func gap(before index: Int, in subviews: Subviews) -> CGFloat {
      guard index > 0 else { return 0 }
      return subviews[index][IsRuled.self] && subviews[index - 1][IsRuled.self] ? 0 : spacing
    }
  }
#endif
