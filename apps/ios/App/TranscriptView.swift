import SwiftUI
import Textual
import ZuseCore

#if os(iOS)
  import UIKit
#endif

extension EnvironmentValues {
  /// How tall a conversation is with what is over its end, above the keyboard.
  @Entry var chatRoom: CGFloat = .infinity
}

/// A conversation with the composer over its end.
struct ChatColumn<Composer: View, Conversation: View>: View {
  /// Messages run under the composer. Off while a card sits there, which has to read clearly.
  var fades = true
  @ViewBuilder let composer: () -> Composer
  @ViewBuilder let conversation: (_ composerHeight: CGFloat) -> Conversation
  @State private var composerHeight: CGFloat = 56
  @State private var room: CGFloat = .infinity
  var body: some View {
    VStack(spacing: 0) { conversation(composerHeight) }
      // An empty conversation is as narrow as its rows, and the composer would be too.
      .frame(maxWidth: .infinity, maxHeight: .infinity)
      .onGeometryChange(for: CGFloat.self) {
        $0.size.height
      } action: {
        room = $0
      }
      .background(AppTheme.surface)
      .overlay(alignment: .bottom) {
        composer()
          .environment(\.chatRoom, room)
          // Before its text field is set up the composer would take all the height there is, and
          // making room for that would give it more.
          .fixedSize(horizontal: false, vertical: true)
          .onGeometryChange(for: CGFloat.self) {
            $0.size.height
          } action: {
            composerHeight = $0
          }
          .background { if fades { ChatBottomFade() } }
      }
  }
}

/// Behind the composer: messages fade as they reach it and stay faint below it, down to the edge
/// of the screen.
struct ChatBottomFade: View {
  @Environment(\.pageBleed) private var bleed
  private static let reach: CGFloat = 64
  var body: some View {
    GeometryReader { geometry in
      LinearGradient(
        stops: [
          .init(color: AppTheme.surface.opacity(0), location: 0),
          .init(color: AppTheme.surface.opacity(0.72), location: 0.45),
          .init(color: AppTheme.surface.opacity(0.85), location: 1),
        ], startPoint: .top, endPoint: .bottom
      )
      .frame(height: geometry.size.height + Self.reach + bleed.bottom)
      .offset(y: -Self.reach)
      .allowsHitTesting(false)
    }
  }
}

#if os(iOS)
  /// The conversation, newest at the bottom. SwiftUI lays rows out one after another at their
  /// real height, so they can't overlap or jump while they measure. The list follows new content
  /// only while the reader is at the latest message; scrolled back, what they read stays put.
  ///
  /// The rows are not in a lazy stack. One places rows it hasn't drawn by guessing their height,
  /// and among replies many screens tall the guesses are so far out that a chat can open on blank
  /// space, or freeze while they are corrected back and forth. Instead only the newest page is
  /// drawn, and another each time the reader comes near the top.
  struct TranscriptView: View {
    let messages: [ChatMessage]
    /// Just sent: shown after `messages` until they arrive there.
    var sending: [ChatMessage] = []
    let sessionID: String
    let rpc: RPCClient?
    /// The host reports a turn in progress.
    var running = false
    /// What the chat's computer is doing before it can answer, if it isn't ready yet.
    var starting: ChatStarting?
    var bottomInset: CGFloat = 0
    /// The computer has messages older than `messages`.
    var hasEarlier = false
    var loadingEarlier = false
    /// The page in front; the ones beside it stay on what fits the screen.
    var front = true
    var loadEarlier: () -> Void = {}
    var respond: ((ChatMessage, String) async throws -> Void)?
    /// Opens the computer's working changes from a turn's changes card.
    var openChanges: (() -> Void)?
    var openFile: OpenChatFile?

    /// The first message shown while the reader is scrolled back; `nil` at the latest message,
    /// where the page follows the end of the chat.
    @State private var oldest: String?
    @State private var settling: Task<Void, Never>?
    /// About how many characters are drawn, until the page is. A chat opens on what fits the
    /// screen; drawing all of it would hold up the tap that opened it.
    @State private var drawn: Int? = Self.openingSize
    @State private var fillTask: Task<Void, Never>?
    /// About five screens of prose: quick to draw while scrolling, and more than a screen ahead.
    private static let pageSize = 4_000
    private static let openingSize = 900
    var body: some View {
      let start =
        oldest.flatMap { id in messages.firstIndex { $0.id == id } }
        ?? ChatTimeline.pageStart(
          messages, before: messages.count, size: min(drawn ?? Self.pageSize, Self.pageSize))
      let shown = start > 0 ? Array(messages[start...]) : messages
      let items = ChatTimeline.project(
        shown, running: running, sending: sending, starting: starting)
      TranscriptScroll(
        sessionID: sessionID, items: items, tails: tails(items), filling: drawn != nil,
        fill: { drawn = .max },
        hasEarlier: start > 0 || hasEarlier, loadingEarlier: start == 0 && loadingEarlier,
        waiting: start > 0,
        showEarlier: {
          if start > 0 {
            let page = ChatTimeline.pageStart(messages, before: start, size: Self.pageSize)
            oldest = messages[page].id
          } else if hasEarlier, !loadingEarlier {
            // What arrives waits above until it is asked for.
            oldest = messages.first?.id
            loadEarlier()
          }
        },
        followingChanged: { following in
          settling?.cancel()
          guard following else {
            oldest = shown.first?.id
            return
          }
          // Letting go of earlier messages shortens the list, which mustn't happen under a finger
          // that is still flinging to the end.
          settling = Task {
            try? await Task.sleep(for: .seconds(5))
            if !Task.isCancelled { oldest = nil }
          }
        },
        rpc: rpc, bottomInset: bottomInset, respond: respond, openChanges: openChanges,
        openFile: openFile
      )
      // Each chat keeps its own scroll state and opens at its latest message.
      .id(sessionID)
      .opensSubagents(rpc: rpc)
      // Not a `task`: one that starts as the page slides in can be cancelled for good, and what
      // it hadn't filled in would stay missing.
      .onChange(of: front && !messages.isEmpty, initial: true) { _, ready in
        fillTask?.cancel()
        fillTask = ready && drawn != nil ? Task { await fillPage() } : nil
      }
      .onChange(of: sessionID) {
        settling?.cancel()
        oldest = nil
      }
    }
    /// The rest of the page, a little at a time while nothing is moving.
    private func fillPage() async {
      guard drawn != nil else { return }
      let start = ChatTimeline.pageStart(
        messages, before: messages.count, size: Self.pageSize)
      let whole = messages[start...].reduce(0) { $0 + 100 + $1.text.utf8.count }
      // The page slides in first.
      try? await Task.sleep(for: .milliseconds(500))
      while !Task.isCancelled, let size = drawn {
        let waited = ContinuousClock.now
        while ScreenMotion.active, !Task.isCancelled, ContinuousClock.now - waited < .seconds(1) {
          try? await Task.sleep(for: .milliseconds(50))
        }
        guard !Task.isCancelled else { return }
        drawn = size < whole ? size + 1_200 : nil
        try? await Task.sleep(for: .milliseconds(100))
      }
    }
    /// How much to draw of the replies there isn't room for yet.
    private func tails(_ items: [TimelineItem]) -> [String: Int] {
      guard var room = drawn else { return [:] }
      var tails: [String: Int] = [:]
      for case .reply(let reply) in items.reversed() {
        let size = reply.text.utf8.count
        if size > room { tails[reply.id] = room }
        room = max(0, room - size)
      }
      return tails
    }
  }

  /// One message row. It compares only its content, so an update re-renders the rows that
  /// changed (a streaming reply) rather than every visible row.
  private struct TranscriptRow: View, @MainActor Equatable {
    let item: TimelineItem
    let tail: Int?
    let sessionID: String
    let rpc: RPCClient?
    let respond: ((ChatMessage, String) async throws -> Void)?
    let openChanges: (() -> Void)?
    let openFile: OpenChatFile?
    static func == (lhs: Self, rhs: Self) -> Bool {
      lhs.item == rhs.item && lhs.tail == rhs.tail && lhs.rpc === rhs.rpc
        && (lhs.respond == nil) == (rhs.respond == nil)
        && (lhs.openChanges == nil) == (rhs.openChanges == nil)
        && (lhs.openFile == nil) == (rhs.openFile == nil)
    }
    var body: some View {
      TimelineItemView(
        item: item, tail: tail, sessionID: sessionID, rpc: rpc, respond: respond,
        resize: TranscriptScroll.resizeInPlace,
        openChanges: openChanges, openFile: openFile)
    }
  }

  /// A small on-device log of transcript trouble (sizes and counts, never message text), in
  /// `tmp/transcript-events.log`, to copy off a test phone over USB.
  enum TranscriptLog {
    @MainActor static func note(_ event: String) {
      let url = FileManager.default.temporaryDirectory.appendingPathComponent(
        "transcript-events.log")
      let line = "\(Date().ISO8601Format()) \(event)\n"
      if let handle = try? FileHandle(forWritingTo: url) {
        defer { try? handle.close() }
        // Kept small: a long-running phone doesn't grow it past about 200 KB.
        if (try? handle.seekToEnd()) ?? 0 > 200_000 { try? handle.truncate(atOffset: 0) }
        try? handle.write(contentsOf: Data(line.utf8))
      } else {
        try? Data(line.utf8).write(to: url)
      }
    }
  }

  /// Keeps the list where the reader expects it as content changes size: at the end while
  /// following, and at the same message while earlier ones are added above. It moves the scroll
  /// view in the same pass as its content, which neither stops a fling nor shows a jump.
  @MainActor private final class ScrollKeeper {
    var following = true
    /// A fling or a bounce is moving the list.
    var decelerating = false
    private weak var scroll: UIScrollView?
    private var observations: [NSKeyValueObservation] = []
    private var size = CGSize.zero

    func attach(_ view: UIView) {
      var parent = view.superview
      while let next = parent, !(next is UIScrollView) { parent = next.superview }
      guard let found = parent as? UIScrollView, found !== scroll else { return }
      scroll = found
      size = found.bounds.size
      observations = [
        found.observe(\.contentSize) { [weak self] _, _ in
          MainActor.assumeIsolated { self?.follow() }
        },
        found.observe(\.contentInset) { [weak self] _, _ in
          MainActor.assumeIsolated { self?.follow() }
        },
        // The keyboard and rotation; scrolling alone changes only the origin.
        found.observe(\.bounds) { [weak self] scroll, _ in
          MainActor.assumeIsolated {
            guard let self, scroll.bounds.size != self.size else { return }
            self.size = scroll.bounds.size
            self.follow()
          }
        },
      ]
      follow()
    }
    /// Moves with a message that moved, so it stays where it is on screen.
    func shift(by distance: CGFloat) {
      guard !following, let scroll, distance != 0 else { return }
      scroll.contentOffset.y += distance
    }
    func follow() {
      guard following, let scroll, !scroll.isTracking else { return }
      let inset = scroll.adjustedContentInset
      let end = max(-inset.top, scroll.contentSize.height + inset.bottom - scroll.bounds.height)
      if abs(scroll.contentOffset.y - end) > 0.5 { scroll.contentOffset.y = end }
    }
  }
  /// Finds the scroll view it is in.
  private struct ScrollKeeperAnchor: UIViewRepresentable {
    let keeper: ScrollKeeper
    final class Anchor: UIView {
      var moved: ((UIView) -> Void)?
      override func didMoveToWindow() {
        super.didMoveToWindow()
        if window != nil { moved?(self) }
      }
    }
    func makeUIView(context: Context) -> Anchor {
      let view = Anchor()
      view.isUserInteractionEnabled = false
      view.moved = { [keeper] in keeper.attach($0) }
      return view
    }
    func updateUIView(_ view: Anchor, context: Context) {}
  }

  /// A round button over the bottom of the chat, shown while scrolled back.
  private struct ScrollToLatestButton: View {
    let action: () -> Void
    var body: some View {
      Button(action: action) {
        Image(systemName: "arrow.down")
          .font(.system(size: 15, weight: .semibold))
          .foregroundStyle(.primary)
          .frame(width: 40, height: 40)
          .background(.regularMaterial, in: Circle())
          .overlay(Circle().strokeBorder(Color.primary.opacity(0.08)))
          .shadow(color: .black.opacity(0.12), radius: 8, y: 3)
      }
      .buttonStyle(.plain)
      .contentShape(Circle())
      .accessibilityLabel("Scroll to latest message")
      .accessibilityIdentifier("scroll-to-latest")
    }
  }

  private struct TranscriptScroll: View {
    @Environment(\.conversationAvatar) private var avatar
    @Environment(\.agentAsking) private var asking
    let sessionID: String
    let items: [TimelineItem]
    /// Replies to draw only the end of.
    var tails: [String: Int] = [:]
    /// The rest of the page is still being drawn.
    var filling = false
    var fill: () -> Void = {}
    /// There are messages above the window to reveal.
    var hasEarlier = false
    var loadingEarlier = false
    /// They are on this phone already.
    var waiting = false
    var showEarlier: () -> Void = {}
    /// The reader scrolled back, or returned to the latest message.
    var followingChanged: (Bool) -> Void = { _ in }
    let rpc: RPCClient?
    /// The system already blurs and fades what scrolls under the bar from iOS 26.
    private static var topFade: Double {
      if #available(iOS 26, *) { 0.45 } else { 0.92 }
    }
    @Environment(\.pageBleed) private var bleed
    let bottomInset: CGFloat
    let respond: ((ChatMessage, String) async throws -> Void)?
    let openChanges: (() -> Void)?
    let openFile: OpenChatFile?
    /// Whether new content scrolls into view: true at the latest message, false once the reader
    /// takes hold of the list, and true again when they let go at the bottom.
    @State private var following = !TranscriptPreviewFlags.startAtTop
    /// Whether the reader's finger or a fling is moving the list.
    @State private var scrolling = false
    /// Whether the latest message was in view when the reader's last scroll came to rest; away
    /// from it, a button brings it back.
    @State private var atLatest = true
    /// Within a couple of screens of the oldest message shown.
    @State private var nearTop = false
    @State private var keeper = ScrollKeeper()
    /// A message to hold in place while earlier ones are added above it.
    @State private var held: String?
    private static let rows = "transcript-rows"

    var body: some View {
      ScrollView {
        VStack(spacing: 0) {
          if hasEarlier {
            Button(action: revealEarlier) {
              // The spinner takes the text's place, so the messages below don't move.
              Text("Show earlier messages").font(.footnote.weight(.medium))
                .opacity(loadingEarlier ? 0 : 1)
                .overlay { if loadingEarlier { ProgressView().controlSize(.small) } }
                .foregroundStyle(.secondary).frame(maxWidth: .infinity).padding(.vertical, 12)
            }
            .buttonStyle(.plain).disabled(loadingEarlier)
            .accessibilityIdentifier("show-earlier-messages")
          }
          ForEach(items) { item in
            TranscriptRow(
              item: item, tail: tails[item.id], sessionID: sessionID, rpc: rpc,
              respond: respond, openChanges: openChanges, openFile: openFile
            )
            .equatable()
            // A reply filled in above what the reader scrolled to leaves it in place.
            .onGeometryChange(for: CGFloat?.self) { [filling] geometry in
              filling ? geometry.size.height : nil
            } action: { old, new in
              if let old, let new, held == nil { keeper.shift(by: new - old) }
            }
            .onGeometryChange(for: CGFloat?.self) { [held] geometry in
              held == item.id ? geometry.frame(in: .named(Self.rows)).minY : nil
            } action: { old, new in
              if let old, let new { keeper.shift(by: new - old) }
            }
          }
          if let avatar, !asking, let work = InternMotion.current(in: items) {
            HStack(spacing: 12) {
              LiveInternFace(avatar: avatar, act: work.action, size: 42)
                .frame(width: 46, height: 48)
              Text(work.label).font(.subheadline).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 20).padding(.top, 14)
            .frame(maxWidth: 720, alignment: .leading)
            .accessibilityIdentifier("intern-live-activity")
          }
        }
        .coordinateSpace(.named(Self.rows))
        .background(alignment: .top) { ScrollKeeperAnchor(keeper: keeper).frame(height: 1) }
      }
      .defaultScrollAnchor(
        TranscriptPreviewFlags.startAtTop ? .top : .bottom, for: .initialOffset
      )
      .contentMargins(.bottom, bottomInset, for: .scrollContent)
      // Scrolling back to read puts the keyboard away at once, as it did before.
      .scrollDismissesKeyboard(.immediately)
      .onScrollGeometryChange(for: Bool.self) { geometry in
        // Adding messages above while the list bounces at its end would leave it short of the end.
        geometry.contentOffset.y + geometry.contentInsets.top < geometry.containerSize.height * 2
          && !Self.isAtLatest(geometry)
      } action: { _, near in
        nearTop = near
        showEarlierIfNear()
      }
      .onChange(of: following, initial: true) { keeper.following = following }
      .onChange(of: following) {
        followingChanged(following)
        showEarlierIfNear()
      }
      .onChange(of: filling) { showEarlierIfNear() }
      // Earlier messages the computer sent are ready to show.
      .onChange(of: waiting) { showEarlierIfNear() }
      // A short page can leave the reader near the top still.
      .onChange(of: items.first?.id) {
        Task { @MainActor in
          try? await Task.sleep(for: .milliseconds(400))
          showEarlierIfNear()
        }
      }
      // The bars, the composer and the list settling all move the end; following goes with it.
      .onScrollGeometryChange(for: Int.self) { geometry in
        Int(
          geometry.contentSize.height + geometry.contentInsets.bottom
            - geometry.containerSize.height - geometry.contentOffset.y)
      } action: { old, gap in
        if gap != 0, following, !scrolling { keeper.follow() }
        // A fling that reaches the end stays there, whatever arrives while it bounces.
        if old > 0, gap <= 0, keeper.decelerating { following = true }
      }
      // A chat that gets much shorter can leave the view past its end, showing nothing; when it
      // is at rest there, it goes back to the latest message.
      .onScrollGeometryChange(for: Bool.self) { geometry in
        Self.isPastEnd(geometry)
      } action: { _, pastEnd in
        guard pastEnd, !scrolling, !following else { return }
        TranscriptLog.note("past end at rest with \(items.count) rows; returning to the latest")
        jumpToLatest()
      }
      .onScrollPhaseChange { old, phase, context in
        scrolling = phase != .idle
        keeper.decelerating = phase == .decelerating
        ScreenMotion.set(keeper, scrolling)
        if phase == .interacting {
          following = false
        } else if phase == .decelerating, Self.isPulledPastEnd(context.geometry),
          (context.velocity?.dy ?? 0) >= 0
        {
          following = true
        } else if phase == .idle, old == .interacting || old == .decelerating {
          // Only the reader's own scrolling decides; the scroll view's settling never does.
          // Checked when a scroll comes to rest rather than every frame, which a streaming
          // reply would turn into a redraw per frame.
          following = Self.isAtLatest(context.geometry)
          withAnimation(.easeOut(duration: 0.2)) { atLatest = following }
        }
      }
      .onChange(of: items.count) { old, new in
        // A chat that empties while open shows nothing; note it to tell that from a scroll.
        if old > 0, new == 0 { TranscriptLog.note("rows went from \(old) to none") }
      }
      .onDisappear { ScreenMotion.set(keeper, false) }
      .accessibilityIdentifier("chat-transcript")
      .overlay(alignment: .top) {
        // Messages dissolve under the navigation bar, mirroring the fade around the composer.
        LinearGradient(
          stops: [
            .init(color: AppTheme.surface.opacity(Self.topFade), location: 0),
            .init(color: AppTheme.surface.opacity(Self.topFade * 0.8), location: 0.6),
            .init(color: AppTheme.surface.opacity(0), location: 1),
          ], startPoint: .top, endPoint: .bottom
        )
        .frame(height: bleed.top + 28).offset(y: -bleed.top).allowsHitTesting(false)
      }
      .overlay(alignment: .bottom) {
        // Only once the reader has scrolled away: while following, a growing reply can be
        // briefly short of the end without needing the button.
        if !following && !atLatest && !items.isEmpty {
          ScrollToLatestButton { jumpToLatest() }
            .padding(.bottom, bottomInset + 10)
            .transition(.opacity.combined(with: .scale(scale: 0.85)))
        }
      }
    }

    private func revealEarlier() {
      // What opens a partly loaded turn changes identity once the rest of it arrives; its
      // messages don't.
      let message = items.first {
        switch $0 {
        case .user, .reply: true
        default: false
        }
      }
      held = (message ?? items.first)?.id
      Task { @MainActor [held] in
        // Its place is known before anything goes in above it.
        await Task.yield()
        showEarlier()
        // Rows take a moment to reach their full height after they appear.
        try? await Task.sleep(for: .seconds(1))
        if self.held == held { self.held = nil }
      }
    }
    private func showEarlierIfNear() {
      guard nearTop, !following else { return }
      // The rest of the messages on this page come first.
      guard !filling else { return fill() }
      guard hasEarlier, !loadingEarlier else { return }
      revealEarlier()
    }
    /// The button: back to the latest message, following it again.
    private func jumpToLatest() {
      keeper.following = true
      following = true
      withAnimation(.easeOut(duration: 0.2)) { atLatest = true }
      keeper.follow()
    }
    /// Resting beyond the last row by more than a bounce: nothing on screen.
    private static func isPastEnd(_ geometry: ScrollGeometry) -> Bool {
      let end =
        geometry.contentSize.height + geometry.contentInsets.bottom
        - geometry.containerSize.height
      return geometry.contentSize.height > 0 && geometry.contentOffset.y > max(0, end) + 80
    }
    /// Let go beyond the last row, to bounce back to it.
    private static func isPulledPastEnd(_ geometry: ScrollGeometry) -> Bool {
      geometry.contentOffset.y + geometry.containerSize.height
        > geometry.contentSize.height + geometry.contentInsets.bottom
    }
    /// Within a short distance of the end counts as reading the latest message.
    private static func isAtLatest(_ geometry: ScrollGeometry) -> Bool {
      geometry.visibleRect.maxY >= geometry.contentSize.height - 60
    }
    /// A row opening or closing a disclosure changes height in place, without animation.
    static let resizeInPlace: RowResize = { change in
      var quiet = Transaction()
      quiet.disablesAnimations = true
      withTransaction(quiet, change)
    }
  }

#else
  import AppKit

  /// AppKit recycles hosting cells and estimates offscreen row heights.
  struct TranscriptView: NSViewControllerRepresentable {
    let messages: [ChatMessage]
    /// Just sent: shown after `messages` until they arrive there.
    var sending: [ChatMessage] = []
    let sessionID: String
    let rpc: RPCClient?
    /// The host reports a turn in progress.
    var running = false
    /// What the chat's computer is doing before it can answer, if it isn't ready yet.
    var starting: ChatStarting?
    var bottomInset: CGFloat = 0
    var hasEarlier = false
    var loadingEarlier = false
    var front = true
    var loadEarlier: () -> Void = {}
    var respond: ((ChatMessage, String) async throws -> Void)?
    var openChanges: (() -> Void)?
    var openFile: OpenChatFile?
    func makeNSViewController(context: Context) -> MacTranscriptController {
      MacTranscriptController()
    }
    func updateNSViewController(_ controller: MacTranscriptController, context: Context) {
      controller.update(
        ChatTimeline.project(
          messages, running: running, sending: sending, starting: starting), sessionID: sessionID,
        rpc: rpc,
        respond: respond, openChanges: openChanges, openFile: openFile,
        settle: context.environment.settleMessage)
    }
  }

  @MainActor
  final class MacTranscriptController: NSViewController,
    NSTableViewDataSource, NSTableViewDelegate
  {
    private let table = NSTableView()
    private let scroll = NSScrollView()
    private let latest = NSButton(title: "Latest", target: nil, action: nil)
    private var messages: [TimelineItem] = []
    private var sessionID = ""
    private var heights: [String: CGFloat] = [:]
    private var measuredWidth: CGFloat = 0
    private var rpc: RPCClient?
    private var respond: ((ChatMessage, String) async throws -> Void)?
    private var openChanges: (() -> Void)?
    private var openFile: OpenChatFile?
    private var settle: ((String, Bool) -> Void)?
    override func loadView() {
      view = NSView()
      let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("message"))
      column.resizingMask = .autoresizingMask
      table.addTableColumn(column)
      table.headerView = nil
      table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
      table.backgroundColor = .clear
      table.selectionHighlightStyle = .none
      table.intercellSpacing = .zero
      table.rowHeight = 160
      table.usesAutomaticRowHeights = false
      table.dataSource = self
      table.delegate = self
      table.setAccessibilityIdentifier("chat-transcript")
      scroll.documentView = table
      scroll.hasVerticalScroller = true
      scroll.drawsBackground = false
      scroll.translatesAutoresizingMaskIntoConstraints = false
      view.addSubview(scroll)
      latest.target = self
      latest.action = #selector(showLatest)
      latest.bezelStyle = .rounded
      latest.translatesAutoresizingMaskIntoConstraints = false
      latest.isHidden = true
      view.addSubview(latest)
      NSLayoutConstraint.activate([
        scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
        scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
        scroll.topAnchor.constraint(equalTo: view.topAnchor),
        scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        latest.trailingAnchor.constraint(equalTo: view.trailingAnchor, constant: -20),
        latest.bottomAnchor.constraint(equalTo: view.bottomAnchor, constant: -12),
      ])
      scroll.contentView.postsBoundsChangedNotifications = true
      NotificationCenter.default.addObserver(
        self, selector: #selector(boundsChanged),
        name: NSView.boundsDidChangeNotification, object: scroll.contentView)
    }
    @objc private func boundsChanged() { updateLatestButton() }
    func numberOfRows(in tableView: NSTableView) -> Int { messages.count }
    func tableView(_ tableView: NSTableView, shouldSelectRow row: Int) -> Bool { false }
    func tableView(_ tableView: NSTableView, heightOfRow row: Int) -> CGFloat {
      heights[messages[row].id] ?? 120
    }
    func tableViewColumnDidResize(_ notification: Notification) {
      guard abs(measuredWidth - table.bounds.width) > 1 else { return }
      measuredWidth = table.bounds.width
      heights.removeAll()
      table.noteHeightOfRows(withIndexesChanged: IndexSet(integersIn: messages.indices))
    }
    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int)
      -> NSView?
    {
      let id = NSUserInterfaceItemIdentifier("message-cell")
      let cell =
        table.makeView(withIdentifier: id, owner: nil) as? MacMessageCell ?? MacMessageCell()
      cell.identifier = id
      let item = messages[row]
      cell.set(
        TimelineItemView(
          item: item, sessionID: sessionID, rpc: rpc, respond: respond,
          resize: { [weak self] change in
            change()
            DispatchQueue.main.async { self?.measure(item.id) }
          }, openChanges: openChanges, openFile: openFile, settle: settle))
      DispatchQueue.main.async { [weak self] in self?.measure(item.id) }
      return cell
    }
    /// Sizes a visible row to its content after it renders or changes.
    private func measure(_ id: String) {
      guard let index = messages.firstIndex(where: { $0.id == id }),
        let cell = table.view(atColumn: 0, row: index, makeIfNecessary: false) as? MacMessageCell
      else { return }
      let follow = atBottom
      let height = max(24, cell.measuredHeight(width: table.bounds.width))
      guard abs((heights[id] ?? 0) - height) > 1 else { return }
      heights[id] = height
      table.noteHeightOfRows(withIndexesChanged: IndexSet(integer: index))
      if follow { table.scrollRowToVisible(messages.count - 1) }
    }
    func update(
      _ incoming: [TimelineItem], sessionID: String, rpc: RPCClient?,
      respond: ((ChatMessage, String) async throws -> Void)?,
      openChanges: (() -> Void)? = nil, openFile: OpenChatFile? = nil,
      settle: ((String, Bool) -> Void)? = nil
    ) {
      _ = view
      self.settle = settle
      let actionChanged =
        (self.openChanges == nil) != (openChanges == nil)
        || (self.openFile == nil) != (openFile == nil)
      self.openChanges = openChanges
      self.openFile = openFile
      let switched = self.sessionID != sessionID
      let follow = switched || atBottom
      let visible = table.rows(in: scroll.documentVisibleRect)
      let anchor = visible.location < messages.count ? messages[visible.location].id : nil
      let offset =
        visible.location < messages.count
        ? table.rect(ofRow: visible.location).minY - scroll.contentView.bounds.minY : 0
      let structureChanged = switched || messages.map(\.id) != incoming.map(\.id)
      let changed = IndexSet(
        incoming.indices.filter {
          actionChanged || self.rpc !== rpc || $0 >= messages.count || messages[$0] != incoming[$0]
        })
      self.sessionID = sessionID
      self.rpc = rpc
      self.respond = respond
      if switched { heights.removeAll() }
      for index in changed { heights.removeValue(forKey: incoming[index].id) }
      messages = incoming
      if structureChanged {
        table.reloadData()
      } else if !changed.isEmpty {
        table.reloadData(forRowIndexes: changed, columnIndexes: IndexSet(integer: 0))
        table.noteHeightOfRows(withIndexesChanged: changed)
      } else {
        return
      }
      view.layoutSubtreeIfNeeded()
      if follow {
        scrollToLatest(sessionID: sessionID, passes: 3)
      } else if let anchor, let row = messages.firstIndex(where: { $0.id == anchor }) {
        scroll.contentView.scroll(to: NSPoint(x: 0, y: table.rect(ofRow: row).minY - offset))
        scroll.reflectScrolledClipView(scroll.contentView)
      }
      updateLatestButton()
    }
    private var atBottom: Bool {
      table.bounds.height - scroll.documentVisibleRect.maxY < 100
    }
    private func updateLatestButton() { latest.isHidden = messages.isEmpty || atBottom }
    @objc private func showLatest() { scrollToLatest(sessionID: sessionID, passes: 3) }
    private func scrollToLatest(sessionID: String, passes: Int) {
      guard self.sessionID == sessionID, !messages.isEmpty else { return }
      table.scrollRowToVisible(messages.count - 1)
      updateLatestButton()
      if passes > 0 {
        DispatchQueue.main.async { [weak self] in
          self?.scrollToLatest(sessionID: sessionID, passes: passes - 1)
        }
      }
    }
  }

  @MainActor private final class MacMessageCell: NSTableCellView {
    private var hosting: NSHostingView<TimelineItemView>?
    func measuredHeight(width: CGFloat) -> CGFloat {
      frame.size.width = width
      layoutSubtreeIfNeeded()
      return hosting?.fittingSize.height ?? 160
    }
    func set(_ content: TimelineItemView) {
      if let hosting {
        hosting.rootView = content
        return
      }
      let hosting = NSHostingView(rootView: content)
      hosting.translatesAutoresizingMaskIntoConstraints = false
      addSubview(hosting)
      NSLayoutConstraint.activate([
        hosting.leadingAnchor.constraint(equalTo: leadingAnchor),
        hosting.trailingAnchor.constraint(equalTo: trailingAnchor),
        hosting.topAnchor.constraint(equalTo: topAnchor),
        hosting.bottomAnchor.constraint(equalTo: bottomAnchor),
      ])
      self.hosting = hosting
    }
  }

#endif
