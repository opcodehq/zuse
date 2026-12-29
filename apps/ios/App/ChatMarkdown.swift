import SwiftUI
import Textual
import WebKit
import ZuseCore

typealias OpenChatFile = @MainActor @Sendable (ChatFilePreviewTarget, String) -> Void

private struct OpenChatFileKey: EnvironmentKey {
  static let defaultValue: OpenChatFile? = nil
}
extension EnvironmentValues {
  var openChatFile: OpenChatFile? {
    get { self[OpenChatFileKey.self] }
    set { self[OpenChatFileKey.self] = newValue }
  }
}

struct ChatMarkdown: View {
  /// `reply` is an agent's answer; `compact` is secondary prose such as reasoning or narration.
  enum Size {
    case standard, reply, compact
    var font: Font {
      switch self {
      case .standard: .subheadline
      case .reply: .system(size: 16)
      case .compact: .system(size: 14)
      }
    }
  }
  @Environment(\.openChatFile) private var openChatFile
  let text: String
  var size: Size = .standard
  /// Draws only the end, about this many characters.
  var tail: Int?
  private var blocks: ArraySlice<MarkdownBlock> {
    let blocks = MarkdownBlockCache.blocks(for: text)
    return tail.map { MarkdownBlock.tail(blocks, size: $0) } ?? blocks[...]
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      ForEach(blocks) { block in
        if block.kind == .diagram {
          DiagramView(source: block.content)
        } else if case .picture(let name) = block.kind {
          // The block's place says which row it is, not which picture.
          if block.isRemote {
            RemotePicture(address: block.content, name: name)
          } else {
            InlinePicture(path: block.content, name: name).id(block.content)
          }
        } else if block.kind == .page {
          AgentPageView(path: block.content).id(block.content)
        } else if block.kind == .fileCitation {
          Button {
            openChatFile?(
              ChatFilePreviewTarget(path: block.content),
              (block.content as NSString).lastPathComponent)
          } label: {
            HStack(spacing: 10) {
              Image(systemName: "doc.text").foregroundStyle(AppTheme.accent)
              VStack(alignment: .leading, spacing: 3) {
                Text((block.content as NSString).lastPathComponent).font(
                  .subheadline.weight(.medium))
                Text(block.content).font(.caption).foregroundStyle(.secondary)
                  .lineLimit(2).truncationMode(.middle)
              }
              Spacer(minLength: 4)
              Image(systemName: "arrow.up.right.square").foregroundStyle(.secondary)
            }
            .padding(12).background(AppTheme.bubble, in: RoundedRectangle(cornerRadius: 12))
          }
          .buttonStyle(.plain).disabled(openChatFile == nil)
          .accessibilityIdentifier("file-citation-\((block.content as NSString).lastPathComponent)")
          .accessibilityHint("Opens a preview beside this chat")
        } else {
          ChatProse(text: block.content, size: size).equatable()
            .padding(.top, block.startsWithHeading && block.id > 0 ? 8 : 0)
        }
      }
    }
  }
}

/// A stretch of prose, redrawn only when its text changes.
private struct ChatProse: View, @MainActor Equatable {
  let text: String
  let size: ChatMarkdown.Size
  private static let inline = InlineStyle()
    .code(
      .monospaced, .fontScale(0.88),
      .backgroundColor(DynamicColor(light: .black.opacity(0.045), dark: .white.opacity(0.08)))
    )
    .strong(.fontWeight(.semibold))
    .link(.foregroundColor(AppTheme.link))
  var body: some View {
    #if os(iOS)
      if size == .reply, let prose = ReplyText.prose(text) {
        ReplyTextView(text: prose).frame(maxWidth: .infinity, alignment: .leading)
      } else {
        structured
      }
    #else
      structured
    #endif
  }
  private var structured: some View {
    StructuredText(markdown: text, syntaxExtensions: [.math])
      .font(size.font)
      // About 16 on 24 for replies: room to breathe without looking double-spaced.
      .textual.lineSpacing(.fontScaled(size == .reply ? 0.36 : 0.26))
      .textual.blockSpacing(.fontScaled(top: 0.55, bottom: 0.55))
      .textual.listItemSpacing(.fontScaled(top: 0.18, bottom: 0.18))
      .textual.unorderedListMarker(ChatListMarker())
      .textual.inlineStyle(Self.inline)
      .textual.headingStyle(ChatHeadingStyle())
      .textual.codeBlockStyle(ChatCodeBlockStyle())
      .textual.tableStyle(ChatTableStyle())
      .textual.tableCellStyle(ChatTableCellStyle())
      .textual.blockQuoteStyle(ChatBlockQuoteStyle())
      #if os(macOS)
        .textual.textSelection(.enabled)
      #endif
  }
}

/// Draws a little of everything unseen soon after launch. The first reply on screen would
/// otherwise wait for the text system and the code colours to load, just as its chat slides in.
struct ChatMarkdownWarmUp: View {
  @State private var drawing = false
  var body: some View {
    ZStack {
      if drawing {
        ChatMarkdown(text: "## A\n- **b** `c`\n\n```swift\nlet d = 1\n```", size: .reply)
          .frame(width: 300, height: 1).clipped().opacity(0)
      }
    }
    .allowsHitTesting(false).accessibilityHidden(true)
    .task {
      try? await Task.sleep(for: .seconds(1))
      drawing = true
      try? await Task.sleep(for: .seconds(1))
      drawing = false
    }
  }
}

/// Parsing markdown on every `body` evaluation is wasteful: a streaming reply re-parses its
/// whole growing text each token, and a parent invalidation re-parses every static row. Cache the
/// blocks by their source text so unchanged text is parsed once. All markdown rendering happens on
/// the main actor, so the cache needs no locking.
@MainActor private enum MarkdownBlockCache {
  private final class Box {
    let blocks: [MarkdownBlock]
    init(_ blocks: [MarkdownBlock]) { self.blocks = blocks }
  }
  private static let cache: NSCache<NSString, Box> = {
    let cache = NSCache<NSString, Box>()
    cache.countLimit = 256
    return cache
  }()
  static func blocks(for text: String) -> [MarkdownBlock] {
    let key = text as NSString
    if let hit = cache.object(forKey: key) { return hit.blocks }
    let blocks = MarkdownBlock.parse(text)
    cache.setObject(Box(blocks), forKey: key)
    return blocks
  }
}

/// A small, muted dot: lists read as rhythm, not as a column of heavy bullets.
private struct ChatListMarker: StructuredText.UnorderedListMarker {
  func makeBody(configuration: Configuration) -> some View {
    Circle()
      .fill(Color.secondary.opacity(configuration.indentationLevel > 1 ? 0.45 : 0.75))
      .frame(width: 5, height: 5)
      .textual.frame(minWidth: .fontScaled(1.1), alignment: .center)
  }
}

/// Headings sized for a chat column rather than a document page, set in a calm medium weight.
private struct ChatHeadingStyle: StructuredText.HeadingStyle {
  func makeBody(configuration: Configuration) -> some View {
    let scales: [CGFloat] = [1.25, 1.15, 1.06, 1, 1, 0.94]
    configuration.label
      .textual.fontScale(scales[min(configuration.headingLevel, 6) - 1])
      .textual.blockSpacing(.fontScaled(top: 1.0, bottom: 0.3))
      .fontWeight(.medium)
  }
}

/// A quiet code card: a tinted surface, the language and a copy button, nothing else.
private struct ChatCodeBlockStyle: StructuredText.CodeBlockStyle {
  func makeBody(configuration: Configuration) -> some View {
    VStack(alignment: .leading, spacing: 0) {
      HStack(spacing: 6) {
        Text(configuration.languageHint?.lowercased() ?? "code")
          .font(.system(size: 11.5, weight: .medium, design: .monospaced))
          .foregroundStyle(.tertiary)
        Spacer(minLength: 8)
        CopyButton(label: "Copy code") { configuration.codeBlock.copyToPasteboard() }
      }
      .padding(.leading, 12).padding(.trailing, 2).frame(height: 30)
      Overflow {
        configuration.label
          .textual.lineSpacing(.fontScaled(0.32))
          .textual.fontScale(0.82)
          .fixedSize(horizontal: false, vertical: true)
          .monospaced()
          .padding(.horizontal, 12).padding(.bottom, 12)
      }
    }
    .background(AppTheme.codeBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    .textual.blockSpacing(.fontScaled(top: 0.7, bottom: 0.7))
  }
}

/// Tables stay light: a ruled header and hairlines between rows, no box or column lines.
private struct ChatTableStyle: StructuredText.TableStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .textual.tableCellSpacing(horizontal: 0, vertical: 1)
      .textual.blockSpacing(.fontScaled(top: 0.7, bottom: 0.7))
      .textual.tableOverlay { layout in
        Canvas { context, _ in
          for (index, divider) in layout.horizontalDividers().enumerated() {
            // The gap between rows is wider than the rule in it.
            let rule = CGRect(x: divider.minX, y: divider.midY, width: divider.width, height: 1)
            context.fill(Path(rule), with: .color(.primary.opacity(index == 0 ? 0.16 : 0.08)))
          }
        }
      }
  }
}

private struct ChatTableCellStyle: StructuredText.TableCellStyle {
  func makeBody(configuration: Configuration) -> some View {
    configuration.label
      .fontWeight(configuration.row == 0 ? .semibold : .regular)
      .textual.fontScale(0.92)
      .padding(.vertical, 7)
      .padding(.leading, configuration.column == 0 ? 0 : 10).padding(.trailing, 14)
  }
}

private struct ChatBlockQuoteStyle: StructuredText.BlockQuoteStyle {
  func makeBody(configuration: Configuration) -> some View {
    HStack(spacing: 10) {
      RoundedRectangle(cornerRadius: 1.5).fill(Color.primary.opacity(0.18)).frame(width: 3)
      configuration.label.foregroundStyle(.secondary)
    }
    .fixedSize(horizontal: false, vertical: true)
  }
}

/// A small icon button that confirms with a checkmark.
struct CopyButton: View {
  var label = "Copy"
  var size: CGFloat = 13
  var tone: HierarchicalShapeStyle = .secondary
  let copy: () -> Void
  @State private var copied = false
  var body: some View {
    Button {
      copy()
      copied = true
      Task {
        try? await Task.sleep(for: .seconds(1.5))
        copied = false
      }
    } label: {
      Image(systemName: copied ? "checkmark" : "square.on.square")
        .font(.system(size: size, weight: .medium))
        .foregroundStyle(tone)
        .frame(width: 30, height: 30).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel(copied ? "Copied" : label)
  }
}

private struct DiagramView: View {
  let source: String
  @State private var fullScreen = false
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      DiagramWebView(source: source).frame(height: 280)
      HStack {
        Button("Expand diagram", systemImage: "arrow.up.left.and.arrow.down.right") {
          fullScreen = true
        }
        Spacer()
        Button("Copy source", systemImage: "doc.on.doc") { NativePlatform.copy(source) }
      }.font(.caption)
    }.sheet(isPresented: $fullScreen) {
      NavigationStack {
        DiagramWebView(source: source).navigationTitle("Diagram").compactNavigationTitle()
          .toolbar {
            ToolbarItem(placement: .confirmationAction) { Button("Done") { fullScreen = false } }
          }
      }.nativeSheetSize(width: 720, height: 540)
    }
  }
}

#if os(macOS)
  private typealias DiagramRepresentable = NSViewRepresentable
#else
  private typealias DiagramRepresentable = UIViewRepresentable
#endif

private struct DiagramWebView: DiagramRepresentable {
  let source: String
  func makeCoordinator() -> Coordinator { Coordinator(source) }
  #if os(macOS)
    func makeNSView(context: Context) -> WKWebView { makeWebView(context: context) }
    func updateNSView(_ view: WKWebView, context: Context) { updateWebView(view, context: context) }
    static func dismantleNSView(_ view: WKWebView, coordinator: Coordinator) { dismantle(view) }
  #else
    func makeUIView(context: Context) -> WKWebView { makeWebView(context: context) }
    func updateUIView(_ view: WKWebView, context: Context) { updateWebView(view, context: context) }
    static func dismantleUIView(_ view: WKWebView, coordinator: Coordinator) { dismantle(view) }
  #endif
  private func makeWebView(context: Context) -> WKWebView {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    let view = WKWebView(frame: .zero, configuration: configuration)
    view.navigationDelegate = context.coordinator
    #if os(iOS)
      view.isOpaque = false
      view.backgroundColor = .clear
      view.scrollView.backgroundColor = .clear
    #else
      view.setValue(false, forKey: "drawsBackground")
    #endif
    if let file = Bundle.main.url(forResource: "Diagram", withExtension: "html") {
      view.loadFileURL(file, allowingReadAccessTo: file.deletingLastPathComponent())
    }
    return view
  }
  private func updateWebView(_ view: WKWebView, context: Context) {
    if context.coordinator.source != source {
      context.coordinator.source = source
      context.coordinator.render(view)
    }
  }
  private static func dismantle(_ view: WKWebView) {
    view.stopLoading()
    view.navigationDelegate = nil
  }
  final class Coordinator: NSObject, WKNavigationDelegate {
    var source: String
    init(_ source: String) { self.source = source }
    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) { render(webView) }
    func webView(
      _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
      decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
    ) {
      decisionHandler(
        navigationAction.navigationType == .other && navigationAction.request.url?.isFileURL == true
          ? .allow : .cancel)
    }
    func render(_ view: WKWebView) {
      let value = source
      Task { @MainActor in
        _ = try? await view.callAsyncJavaScript(
          "try { await renderDiagram(source) } catch { document.body.textContent = source }",
          arguments: ["source": value], in: nil, contentWorld: .page)
      }
    }
  }
}
