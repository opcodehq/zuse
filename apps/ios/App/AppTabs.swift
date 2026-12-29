import SwiftUI
import ZuseCore

/// The app's top-level tabs: the system tab bar on iPhone, a compact floating bar under
/// full-width lists on iPad (`TabletShell`) and a sidebar on Mac.
enum AppTab: String, Hashable, CaseIterable {
  /// In tab bar order: Chats first, then Interns.
  case chats, interns, prs, more, search
  /// `--tab=<chats|interns|prs|more|search>` picks the first tab for screenshots.
  static var launchArgument: AppTab? {
    #if DEBUG
      for argument in ProcessInfo.processInfo.arguments where argument.hasPrefix("--tab=") {
        return AppTab(rawValue: String(argument.dropFirst("--tab=".count)))
      }
    #endif
    return nil
  }
}

/// The Pull requests tab. Its list arrives with the pull request screens; swap the body for
/// that list when it lands.
struct PullRequestsTab: View {
  let workspace: WorkspaceModel
  @Binding var path: [PullRequestRoute]
  var body: some View {
    if workspace.pullRequests.available || workspace.pullRequests.preview {
      PullRequestNavigator(store: workspace.pullRequests, entry: .list, path: $path)
        .id(ObjectIdentifier(workspace.pullRequests))
    } else {
      NavigationStack { PullRequestsPlaceholder() }
    }
  }
}

private struct PullRequestsPlaceholder: View {
  var body: some View {
    VStack(spacing: 16) {
      InternsEmptyState(
        symbol: AppIcon.pullRequest, title: "Pull requests",
        detail: "Connect a computer to load its pull requests and save them for offline viewing."
      )
      if let url = URL(string: "https://github.com/pulls") {
        Link("Open on GitHub", destination: url)
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(AppTheme.surface)
    .navigationTitle("Pull requests").compactNavigationTitle()
  }
}

/// Search across Interns, chats and issues. Picking a result opens it in its own tab.
struct SearchView: View {
  let workspace: WorkspaceModel
  @Binding var query: String
  let openIntern: (String) -> Void
  let openChat: (SessionRow) -> Void
  let openCloud: (CloudChat) -> Void
  let openIssue: (IssueEntry) -> Void
  /// Off when the field lives elsewhere, like the wide layout's sidebar.
  var searchable = true

  var body: some View {
    let store = workspace.interns
    let results = SearchResults(workspace: workspace, query: query)
    let needle = results.needle
    let interns = results.interns
    let names = results.projectNames
    let sessions = results.sessions
    let clouds = results.clouds
    let issues = results.issues
    List {
      if needle.isEmpty {
        InternsEmptyState(
          symbol: "magnifyingglass", title: "Search Zuse",
          detail: "Find Interns, chats and issues by name."
        )
        .chatsRow(minHeight: 0).padding(.top, 72)
      } else if interns.isEmpty && sessions.isEmpty && clouds.isEmpty && issues.isEmpty {
        ContentUnavailableView.search(text: needle).chatsRow(minHeight: 0).padding(.top, 40)
      }
      if !needle.isEmpty && !interns.isEmpty {
        header("Interns")
        ForEach(interns) { intern in
          Button {
            openIntern(intern.id)
          } label: {
            InternListRow(
              intern: intern, working: store.workingCount(intern), busy: false,
              preview: store.chats[intern.coordinatorChatId]?.lastMessagePreview,
              updated: store.chats[intern.coordinatorChatId]?.lastMessageAt)
          }
          .buttonStyle(.plain).chatsRow()
        }
      }
      if !needle.isEmpty && (!sessions.isEmpty || !clouds.isEmpty) {
        header("Chats")
        ForEach(sessions) { session in
          Button {
            openChat(session)
          } label: {
            ChatRowLabel(
              title: session.title.isEmpty ? "New chat" : session.title,
              meta: names[session.projectId] ?? "No project"
            ) {
              ProviderMark(providerID: session.providerId, size: 16).foregroundStyle(.secondary)
            }
          }
          .buttonStyle(.plain).chatsRow()
        }
        ForEach(clouds) { chat in
          Button {
            openCloud(chat)
          } label: {
            ChatRowLabel(title: chat.title, meta: chat.summary()) { DitherCloudIcon() }
          }
          .buttonStyle(.plain).chatsRow()
        }
      }
      if !needle.isEmpty && !issues.isEmpty {
        header("Issues")
        ForEach(issues.prefix(30)) { entry in
          Button {
            openIssue(entry)
          } label: {
            IssueListRow(
              issue: entry.issue, intern: store.intern(entry.internID), account: workspace.account)
          }
          .buttonStyle(.plain).chatsRow()
        }
      }
    }
    .listStyle(.plain)
    .scrollContentBackground(.hidden).background(AppTheme.surface)
    .navigationTitle("Search").compactNavigationTitle()
    .modifier(SearchField(enabled: searchable, query: $query))
  }

  private func header(_ title: String) -> some View {
    Text(title).font(.system(size: 14, weight: .medium)).foregroundStyle(.secondary)
      .chatsRow(minHeight: 34).padding(.top, 8)
      .accessibilityAddTraits(.isHeader)
  }
}

private struct SearchField: ViewModifier {
  let enabled: Bool
  @Binding var query: String
  func body(content: Content) -> some View {
    if enabled {
      content.searchable(text: $query, prompt: "Interns, chats and issues")
        .autocorrectionDisabled()
    } else {
      content
    }
  }
}

/// Pages with their own composer hide the iPhone tab bar, like a conversation in Messages.
private struct CompactTabBarHidden: ViewModifier {
  #if os(iOS)
    @Environment(\.horizontalSizeClass) private var sizeClass
  #endif
  func body(content: Content) -> some View {
    #if os(iOS)
      content.toolbar(sizeClass == .compact ? .hidden : .automatic, for: .tabBar)
    #else
      content
    #endif
  }
}

extension View {
  func hidesTabBarWhenCompact() -> some View { modifier(CompactTabBarHidden()) }
}

extension View {
  /// Hides the tab bar on pages with their own bottom controls (a composer, Merge).
  @ViewBuilder func hidesTabBar() -> some View {
    #if os(iOS)
      toolbar(.hidden, for: .tabBar)
    #else
      self
    #endif
  }
}

/// The iPhone tab bar as iOS draws it: it shrinks while you scroll down, and on Chats it carries
/// an "Ask anything" accessory that opens a new chat, the way Music carries its player.
/// Tab bar glyphs drawn at a fixed size. The system tab bar scales vector assets and symbols
/// up to its own icon size but draws a bitmap at its point size, so each glyph is rendered once
/// as a template bitmap. Labels keep the system size.
enum TabIcon {
  static let assetHeight: CGFloat = 19
  static let symbolPointSize: CGFloat = 16
  static let avatarSize: CGFloat = 22

  #if os(iOS)
    /// Drawn once: a new picture makes the tab bar lay itself out again.
    @MainActor private static var drawn: [String: Image] = [:]
    @MainActor private static func once(_ name: String, _ draw: () -> Image) -> Image {
      if let image = drawn[name] { return image }
      let image = draw()
      drawn[name] = image
      return image
    }
  #endif

  @MainActor static func asset(_ name: String) -> Image {
    #if os(iOS)
      return once("asset:" + name) { drawAsset(name) }
    #else
      return Image(name)
    #endif
  }
  @MainActor static func symbol(_ name: String) -> Image {
    #if os(iOS)
      return once("symbol:" + name) { drawSymbol(name) }
    #else
      return Image(systemName: name)
    #endif
  }

  #if os(iOS)
    private static func drawAsset(_ name: String) -> Image {
      guard let source = UIImage(named: name), source.size.height > 0 else { return Image(name) }
      let height = assetHeight
      let size = CGSize(width: height * source.size.width / source.size.height, height: height)
      let drawn = UIGraphicsImageRenderer(size: size).image { _ in
        source.draw(in: CGRect(origin: .zero, size: size))
      }
      return Image(uiImage: drawn.withRenderingMode(.alwaysTemplate))
    }
    private static func drawSymbol(_ name: String) -> Image {
      let configuration = UIImage.SymbolConfiguration(pointSize: symbolPointSize, weight: .regular)
      guard let source = UIImage(systemName: name, withConfiguration: configuration) else {
        return Image(systemName: name)
      }
      let drawn = UIGraphicsImageRenderer(size: source.size).image { _ in source.draw(at: .zero) }
      return Image(uiImage: drawn.withRenderingMode(.alwaysTemplate))
    }
  #endif
}

enum NativeTabBar {
  /// iOS 26.1 and later host the Chats ask row in the tab bar; earlier systems keep it under
  /// the list.
  static var hostsAsk: Bool {
    #if os(iOS)
      if #available(iOS 26.1, *) { return true }
    #endif
    return false
  }
}

private struct NativeTabBarModifier: ViewModifier {
  let askEnabled: Bool
  let ask: () -> Void
  let askCloud: (() -> Void)?
  func body(content: Content) -> some View {
    #if os(iOS)
      if #available(iOS 26.1, *) {
        content
          .tabBarMinimizeBehavior(.onScrollDown)
          .tabViewBottomAccessory(isEnabled: askEnabled) {
            AskAccessory(ask: ask, askCloud: askCloud)
          }
      } else if #available(iOS 26, *) {
        content.tabBarMinimizeBehavior(.onScrollDown)
      } else {
        content
      }
    #else
      content
    #endif
  }
}

#if os(iOS)
  /// "Ask anything" in the tab bar: opens a new chat ready to write, or a cloud chat.
  @available(iOS 26.1, *)
  private struct AskAccessory: View {
    let ask: () -> Void
    let askCloud: (() -> Void)?
    @Environment(\.tabViewBottomAccessoryPlacement) private var placement
    var body: some View {
      HStack(spacing: 0) {
        Button(action: ask) {
          HStack(spacing: 10) {
            Image(systemName: "plus").font(.system(size: 16, weight: .medium))
              .foregroundStyle(.primary)
            Text("Ask anything").font(.system(size: 16)).foregroundStyle(.secondary)
              .lineLimit(1)
            Spacer(minLength: 0)
          }
          .padding(.leading, 16)
          .frame(maxHeight: .infinity).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("New chat")
        .accessibilityIdentifier("ask-anything")
        if let askCloud, placement != .inline {
          Button(action: askCloud) {
            Image(systemName: "cloud").font(.system(size: 15, weight: .medium))
              .foregroundStyle(.secondary)
              .frame(width: 48).frame(maxHeight: .infinity).contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel("New cloud chat")
        }
      }
      .composerDrop(enabled: { !NewChatDraft.shared.addingFiles }) { load in
        NewChatDraft.shared.add(load)
        ask()
      }
    }
  }
#endif

extension View {
  func nativeTabBar(
    askEnabled: Bool, ask: @escaping () -> Void, askCloud: (() -> Void)?
  ) -> some View {
    modifier(NativeTabBarModifier(askEnabled: askEnabled, ask: ask, askCloud: askCloud))
  }
}

/// Whether a new chat page opens with its composer focused.
extension EnvironmentValues {
  @Entry var focusesNewChatComposer = false
}
