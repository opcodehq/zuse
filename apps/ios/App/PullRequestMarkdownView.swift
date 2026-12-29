import SwiftUI
import Textual
import ZuseCore

/// A comment or description body, drawn as GitHub does: Markdown, sections that fold, callouts.
struct PullRequestMarkdownText: View {
  let markdown: String
  var size: CGFloat = 16
  var body: some View {
    PullRequestBlocks(blocks: PullRequestBlockCache.blocks(for: markdown), size: size)
  }
}

/// Keeps parsed bodies, so scrolling a conversation doesn't parse them again.
@MainActor private enum PullRequestBlockCache {
  private final class Box {
    let blocks: [PullRequestBlock]
    init(_ blocks: [PullRequestBlock]) { self.blocks = blocks }
  }
  private static let cache: NSCache<NSString, Box> = {
    let cache = NSCache<NSString, Box>()
    cache.countLimit = 128
    return cache
  }()
  static func blocks(for text: String) -> [PullRequestBlock] {
    let key = text as NSString
    if let hit = cache.object(forKey: key) { return hit.blocks }
    let blocks = PullRequestMarkdown.blocks(text)
    cache.setObject(Box(blocks), forKey: key)
    return blocks
  }
}

private struct PullRequestBlocks: View {
  let blocks: [PullRequestBlock]
  let size: CGFloat
  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
        switch block {
        case .markdown(let text):
          StructuredText(markdown: text)
            .font(.system(size: size))
            .textual.headingStyle(CompactHeading())
            .textual.structuredTextStyle(.gitHub)
            .textual.listItemSpacing(.fontScaled(top: 0.15, bottom: 0.15))
            .textual.textSelection(.enabled)
        case .section(let title, let open, let content):
          PullRequestSection(title: title, content: content, size: size, open: open)
        case .quote(let content):
          PullRequestBlocks(blocks: content, size: size)
            .foregroundStyle(.secondary)
            .modifier(LeadingBar(tint: Color.primary.opacity(0.15)))
        case .alert(let kind, let content):
          VStack(alignment: .leading, spacing: 8) {
            Label(kind.title, systemImage: kind.symbol)
              .font(.system(size: size - 1, weight: .semibold))
              .foregroundStyle(kind.tint)
            PullRequestBlocks(blocks: content, size: size)
          }
          .modifier(LeadingBar(tint: kind.tint))
        }
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
  }
}

/// A `<details>` section: its title, and what it holds once opened.
private struct PullRequestSection: View {
  let title: String
  let content: [PullRequestBlock]
  let size: CGFloat
  @State var open: Bool
  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      Button {
        withAnimation(.snappy(duration: 0.2)) { open.toggle() }
      } label: {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
          Image(systemName: "chevron.right")
            .font(.system(size: 11, weight: .semibold)).foregroundStyle(.secondary)
            .rotationEffect(.degrees(open ? 90 : 0))
            .frame(width: 12)
          InlineText(markdown: title)
            .font(.system(size: size, weight: .medium))
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 8)
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityValue(open ? "Expanded" : "Collapsed")
      if open {
        PullRequestBlocks(blocks: content, size: size).padding(.leading, 20)
      }
    }
  }
}

private struct LeadingBar: ViewModifier {
  let tint: Color
  func body(content: Content) -> some View {
    content.padding(.leading, 14)
      .overlay(alignment: .leading) { Capsule().fill(tint).frame(width: 3) }
  }
}

extension PullRequestAlert {
  fileprivate var symbol: String {
    switch self {
    case .note: "info.circle"
    case .tip: "lightbulb"
    case .important: "exclamationmark.bubble"
    case .warning: "exclamationmark.triangle"
    case .caution: "exclamationmark.octagon"
    }
  }
  fileprivate var tint: Color {
    switch self {
    case .note: .blue
    case .tip: PullRequestTint.open
    case .important: PullRequestTint.merged
    case .warning: PullRequestTint.attention
    case .caution: PullRequestTint.closed
    }
  }
}

/// GitHub's headings, scaled for a phone: a little larger than body text, no rules.
private struct CompactHeading: StructuredText.HeadingStyle {
  private static let scales: [CGFloat] = [1.25, 1.15, 1.06, 1, 0.94, 0.9]
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .textual.fontScale(Self.scales[min(max(configuration.headingLevel, 1), 6) - 1])
      .textual.blockSpacing(.fontScaled(top: 0.9, bottom: 0.35))
      .fontWeight(.semibold)
  }
}
