#if canImport(SwiftUI)
  import SwiftUI

  /// Draws a widget from the top, and leaves out whole items there is no room for.
  public struct AgentWidgetView: View {
    private let widget: AgentWidget
    /// Shown next to the title: when it was last saved, so old news doesn't look new.
    private let saved: Text?
    /// Between a widget's parts; the Home Screen has less room than a page.
    private let spacing: CGFloat
    /// Links need more room than a small Home Screen widget has.
    private let buttons: Bool
    /// Where a tap on a link or a button goes; nil is a button for the chat.
    private let destination: (URL?) -> URL?

    public init(
      _ widget: AgentWidget, saved: Text? = nil, spacing: CGFloat = 8, buttons: Bool = true,
      destination: @escaping (URL?) -> URL?
    ) {
      self.widget = widget
      self.saved = saved
      self.spacing = spacing
      self.buttons = buttons
      self.destination = destination
    }

    public var body: some View {
      FittingStack(spacing: spacing) {
        HStack(spacing: 8) {
          Text(widget.title).fontWeight(.medium).lineLimit(1)
          Spacer(minLength: 0)
          saved?.lineLimit(1).fixedSize()
        }
        .font(.caption).foregroundStyle(.secondary)
        ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
          switch line {
          case .item(let item): ItemView(item: item, destination: destination)
          case .entry(let entry): EntryView(entry: entry, destination: destination)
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
        switch item {
        case .list(let entries): entries.map(Line.entry)
        case .button where !buttons: []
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
  }

  /// Behind a button and the empty part of a gauge.
  private let quietFill = Color.primary.opacity(0.09)

  private struct ItemView: View {
    let item: AgentWidget.Item
    let destination: (URL?) -> URL?
    /// The app's lime.
    private let accent = Color(red: 140 / 255, green: 201 / 255, blue: 33 / 255)

    var body: some View {
      switch item {
      case .text(let text, let style, let tone):
        Text(text)
          .font(style == .title ? .headline : style == .caption ? .caption : .subheadline)
          .foregroundStyle(tone.color(style == .caption ? .secondary : .primary))
          .lineLimit(3)
          .fixedSize(horizontal: false, vertical: true)
      case .number(let value, let label, let tone):
        VStack(alignment: .leading, spacing: 0) {
          Text(value).font(.title.weight(.semibold)).monospacedDigit()
            .foregroundStyle(tone.color(.primary))
          Text(label).font(.caption).foregroundStyle(.secondary)
        }
        .lineLimit(1).minimumScaleFactor(0.7)
        .accessibilityElement(children: .combine)
      case .gauge(let label, let value, let text, let tone):
        VStack(spacing: 6) {
          HStack(spacing: 8) {
            Text(label).lineLimit(1)
            Spacer(minLength: 0)
            Text(text).monospacedDigit().foregroundStyle(.secondary).fixedSize()
          }
          .font(.caption)
          Capsule().fill(quietFill).frame(height: 6)
            .overlay(alignment: .leading) {
              GeometryReader { bar in
                Capsule().fill(tone.color(accent)).frame(width: bar.size.width * value)
              }
            }
        }
        .accessibilityElement()
        .accessibilityLabel(label).accessibilityValue(text)
      case .button(let label, let link):
        let title = Text(label).font(.footnote.weight(.medium)).lineLimit(1)
          .frame(maxWidth: .infinity).padding(.vertical, 9).padding(.horizontal, 12)
          .background(quietFill, in: RoundedRectangle(cornerRadius: 12))
        if let url = destination(link) {
          Link(destination: url) { title }.foregroundStyle(.primary)
        } else {
          title
        }
      case .row(let items):
        HStack(alignment: .top, spacing: 12) {
          ForEach(Array(items.enumerated()), id: \.offset) { _, item in
            AnyView(ItemView(item: item, destination: destination))
              .frame(maxWidth: .infinity, alignment: .leading)
          }
        }
      case .list(let entries):
        VStack(spacing: 8) {
          ForEach(Array(entries.enumerated()), id: \.offset) { _, entry in
            EntryView(entry: entry, destination: destination)
          }
        }
      }
    }
  }

  private struct EntryView: View {
    let entry: AgentWidget.Entry
    let destination: (URL?) -> URL?

    var body: some View {
      if let link = entry.link, let url = destination(link) {
        Link(destination: url) { row }.foregroundStyle(.primary)
      } else {
        row
      }
    }
    private var row: some View {
      HStack(spacing: 10) {
        if let done = entry.done {
          Image(systemName: done ? "checkmark.circle.fill" : "circle").imageScale(.small)
            .foregroundStyle(.secondary)
            .accessibilityLabel(done ? "Done" : "Not done")
        } else {
          Circle().fill(entry.tone.color(.secondary)).frame(width: 8, height: 8)
            .accessibilityHidden(true)
        }
        Text(entry.text).strikethrough(entry.done == true)
          .foregroundStyle(entry.done == true ? .secondary : .primary)
        Spacer(minLength: 0)
        if let detail = entry.detail {
          Text(detail).font(.caption).foregroundStyle(.secondary)
        }
      }
      .font(.footnote).lineLimit(1)
      .accessibilityElement(children: .combine)
    }
  }

  /// A column that shows only the subviews that fit whole. The first one that doesn't ends it.
  private struct FittingStack: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
      let sizes = subviews.map { $0.sizeThatFits(.init(width: proposal.width, height: nil)) }
      let height = sizes.map(\.height).reduce(0, +) + spacing * CGFloat(max(sizes.count - 1, 0))
      return CGSize(
        width: proposal.width ?? sizes.map(\.width).max() ?? 0,
        height: min(height, proposal.height ?? .infinity))
    }
    func placeSubviews(
      in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
    ) {
      var top = bounds.minY
      for subview in subviews {
        let size = subview.sizeThatFits(.init(width: bounds.width, height: nil))
        if top + size.height <= bounds.maxY + 0.5 {
          subview.place(
            at: CGPoint(x: bounds.minX, y: top), proposal: .init(width: bounds.width, height: size.height))
          top += size.height + spacing
        } else {
          subview.place(at: CGPoint(x: bounds.minX, y: bounds.maxY + 10_000), proposal: .zero)
          top = .infinity
        }
      }
    }
  }
#endif
