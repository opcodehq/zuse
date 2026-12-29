import SwiftUI
import WebKit
import ZuseCore

/// A web page an agent made, read from its computer and drawn where the reply mentions it.
struct AgentPageView: View {
  @Environment(\.chatFiles) private var files
  let path: String
  @State private var source: String?
  @State private var error: String?
  @State private var attempt = 0
  @State private var height: Double = 160
  /// A page costs a process of its own, so one nobody scrolled to has none.
  @State private var seen = false
  @State private var expanded = false
  private var name: String { (path as NSString).lastPathComponent }

  private struct Load: Equatable {
    let path: String
    let rpc: ObjectIdentifier?
    let attempt: Int
  }

  var body: some View {
    content
      .onSeen { if $0 { seen = true } }
      .remeasuresRow(files)
      .task(id: Load(path: path, rpc: files?.rpc.map(ObjectIdentifier.init), attempt: attempt)) {
        await load()
      }
  }

  @ViewBuilder private var content: some View {
    if let source {
      VStack(alignment: .leading, spacing: 4) {
        Group {
          if seen {
            PageSurface(source: source, name: name) { height = $0 }
          } else {
            Color.clear
          }
        }
        .frame(maxWidth: .infinity).frame(height: min(max(height, 32), 2048))
        Button("Open full screen") { expanded = true }
          .font(.system(size: 14, weight: .medium)).foregroundStyle(AppTheme.accent)
          .buttonStyle(.plain).frame(minHeight: 36)
      }
      .sheet(isPresented: $expanded) {
        NavigationStack {
          PageSurface(source: source, name: name, scrolls: true)
            .padding(.horizontal, 12).background(AppTheme.surface)
            .navigationTitle(name).compactNavigationTitle()
            .toolbar {
              ToolbarItem(placement: .confirmationAction) { Button("Done") { expanded = false } }
            }
        }.nativeSheetSize(width: 760, height: 620)
      }
    } else {
      MediaRow(
        icon: "doc.text", title: name, detail: error, busy: error == nil,
        action: error != nil && files?.rpc != nil ? "Retry" : nil
      ) {
        attempt += 1
      }
    }
  }

  private func load() async {
    guard source == nil else { return }
    #if DEBUG
      if let sample = PreviewConversation.page(at: path) {
        source = sample
        return
      }
    #endif
    guard let files, let rpc = files.rpc else {
      error = "Shown once your computer is connected"
      return
    }
    error = nil
    do {
      let data = try await FilePreviews.read(path, chatID: files.chatID, rpc: rpc)
      try Task.checkCancellation()
      let text = String(decoding: data, as: UTF8.self)
      guard text.utf16.count <= AgentPages.limit else {
        throw ClientError("This page is too large to show here.")
      }
      source = text
    } catch {
      if !Task.isCancelled { self.error = error.localizedDescription }
    }
  }
}

/// The page, drawn again when the theme changes, or why it stopped.
private struct PageSurface: View {
  @Environment(\.colorScheme) private var colorScheme
  let source: String
  let name: String
  var scrolls = false
  var onHeight: (Double) -> Void = { _ in }
  @State private var stopped = false
  private static let styles = resource("visualization", "css")
  private static let charts = resource("visualization-charts", "js")
  private static func resource(_ name: String, _ kind: String) -> String {
    Bundle.main.url(forResource: name, withExtension: kind)
      .flatMap { try? String(contentsOf: $0, encoding: .utf8) } ?? ""
  }
  var body: some View {
    if stopped {
      MediaRow(
        icon: "doc.text", title: name,
        detail: "This page stopped. It may need more memory than this device gives it.",
        action: "Retry"
      ) {
        stopped = false
      }
    } else {
      let dark = colorScheme == .dark
      PageWebView(
        document: AgentPages.document(
          source, dark: dark, styles: Self.styles, charts: Self.charts),
        scrolls: scrolls, onHeight: onHeight, onStop: { stopped = true }
      )
      .id(dark)
      .accessibilityLabel(name)
    }
  }
}

#if os(macOS)
  private typealias PageRepresentable = NSViewRepresentable
#else
  private typealias PageRepresentable = UIViewRepresentable
#endif

/// Runs a page with nothing around it: no network, no files, no origin, no way to the app. All it
/// can say is how tall it is, in its title.
private struct PageWebView: PageRepresentable {
  let document: String
  let scrolls: Bool
  let onHeight: (Double) -> Void
  let onStop: () -> Void
  func makeCoordinator() -> Coordinator { Coordinator() }
  #if os(macOS)
    func makeNSView(context: Context) -> Page { make(context) }
    func updateNSView(_ view: Page, context: Context) { update(context) }
    static func dismantleNSView(_ view: Page, coordinator: Coordinator) { coordinator.end(view) }
  #else
    func makeUIView(context: Context) -> Page { make(context) }
    func updateUIView(_ view: Page, context: Context) { update(context) }
    static func dismantleUIView(_ view: Page, coordinator: Coordinator) { coordinator.end(view) }
  #endif

  private func update(_ context: Context) {
    context.coordinator.onHeight = onHeight
    context.coordinator.onStop = onStop
  }

  private func make(_ context: Context) -> Page {
    let configuration = WKWebViewConfiguration()
    configuration.websiteDataStore = .nonPersistent()
    configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
    let view = Page(frame: .zero, configuration: configuration)
    view.document = document
    view.navigationDelegate = context.coordinator
    view.allowsBackForwardNavigationGestures = false
    view.allowsLinkPreview = false
    #if os(iOS)
      view.isOpaque = false
      view.backgroundColor = .clear
      view.scrollView.backgroundColor = .clear
      view.scrollView.isScrollEnabled = scrolls
      view.scrollView.contentInsetAdjustmentBehavior = .never
    #else
      view.setValue(false, forKey: "drawsBackground")
    #endif
    update(context)
    context.coordinator.watch(view)
    return view
  }

  /// Loads once it has a width, so the page is laid out for the room it gets.
  final class Page: WKWebView {
    var document: String?
    private func loadWhenSized() {
      guard bounds.width > 0, let document else { return }
      self.document = nil
      // Without a base address it has no origin to call its own.
      loadHTMLString(document, baseURL: nil)
    }
    #if os(macOS)
      override func layout() {
        super.layout()
        loadWhenSized()
      }
    #else
      override func layoutSubviews() {
        super.layoutSubviews()
        loadWhenSized()
      }
    #endif
  }

  final class Coordinator: NSObject, WKNavigationDelegate {
    var onHeight: (Double) -> Void = { _ in }
    var onStop: () -> Void = {}
    private var opened = false
    private var title: NSKeyValueObservation?

    func watch(_ view: WKWebView) {
      title = view.observe(\.title) { [weak self] view, _ in
        MainActor.assumeIsolated {
          if let height = AgentPages.height(title: view.title) { self?.onHeight(height) }
        }
      }
    }
    func end(_ view: WKWebView) {
      title = nil
      view.stopLoading()
      view.navigationDelegate = nil
    }
    /// The page itself is the only thing that ever loads.
    func webView(
      _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
      decisionHandler: @escaping @MainActor @Sendable (WKNavigationActionPolicy) -> Void
    ) {
      let first = !opened && navigationAction.request.url?.absoluteString == "about:blank"
      opened = true
      decisionHandler(first ? .allow : .cancel)
    }
    func webViewWebContentProcessDidTerminate(_ webView: WKWebView) { onStop() }
  }
}
