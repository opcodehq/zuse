import SwiftUI
import Textual
import ZuseCore

#if os(iOS)
  import UIKit
#endif

#if os(iOS)
  /// The conversation, newest at the bottom. SwiftUI lays rows out one after another at their
  /// real height, so they can't overlap or jump while they measure. The list follows new content
  /// only while the reader is at the latest message; scrolled back, what they read stays put.
  struct TranscriptView: View {
    let messages: [ChatMessage]
    /// Just sent: shown after `messages` until they arrive there.
    var sending: [ChatMessage] = []
    let sessionID: String
    let rpc: RPCClient?
    /// The host reports a turn in progress.
    var running = false
    var bottomInset: CGFloat = 0
    /// The computer has messages older than `messages`.
    var hasEarlier = false
    var loadingEarlier = false
    var loadEarlier: () -> Void = {}
    var respond: ((ChatMessage, String) async throws -> Void)?
    /// Opens the computer's working changes from a turn's changes card.
    var openChanges: (() -> Void)?
    var openFile: OpenChatFile?

    /// How many of the newest messages to render. A long chat opens on its tail and projects only
    /// that window, so opening is fast; scrolling back reveals what's already loaded, then asks the
    /// computer for more.
    @State private var window = Self.initialWindow
    /// The oldest message shown, while more is fetched ahead of the reader: what arrives waits
    /// above it, so nothing on screen moves until they reach the top.
    @State private var oldestShown: String?
    private static let initialWindow = 80
    private static let windowStep = 160
    var body: some View {
      let total = messages.count
      let start = ChatTimeline.windowStart(messages, keeping: window, from: oldestShown)
      let windowed = start > 0 ? Array(messages[start...]) : messages
      TranscriptScroll(
        sessionID: sessionID,
        items: ChatTimeline.project(windowed, running: running, sending: sending),
        hasEarlier: start > 0 || hasEarlier, loadingEarlier: start == 0 && loadingEarlier,
        showEarlier: {
          oldestShown = nil
          // From what is shown, which a turn boundary may have made longer than the window.
          window = total - start + Self.windowStep
          if start == 0 { loadEarlier() }
        },
        fetchAhead: {
          guard start < Self.windowStep / 2, hasEarlier, !loadingEarlier else { return }
          oldestShown = windowed.first?.id
          loadEarlier()
        },
        rpc: rpc, bottomInset: bottomInset, respond: respond, openChanges: openChanges,
        openFile: openFile
      )
      // Each chat keeps its own scroll state and opens at its latest message.
      .id(sessionID)
      // Reopen each chat on its tail rather than wherever the last one was expanded to.
      .task(id: sessionID) {
        window = Self.initialWindow
        oldestShown = nil
      }
    }
  }

  /// One message row. It compares only its content, so an update re-renders the rows that
  /// changed (a streaming reply) rather than every visible row.
  private struct TranscriptRow: View, @MainActor Equatable {
    let item: TimelineItem
    let rpc: RPCClient?
    let respond: ((ChatMessage, String) async throws -> Void)?
    let openChanges: (() -> Void)?
    let openFile: OpenChatFile?
    static func == (lhs: Self, rhs: Self) -> Bool {
      lhs.item == rhs.item && lhs.rpc === rhs.rpc
        && (lhs.respond == nil) == (rhs.respond == nil)
        && (lhs.openChanges == nil) == (rhs.openChanges == nil)
        && (lhs.openFile == nil) == (rhs.openFile == nil)
    }
    var body: some View {
      TimelineItemView(
        item: item, rpc: rpc, respond: respond, resize: TranscriptScroll.resizeInPlace,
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
    let sessionID: String
    let items: [TimelineItem]
    /// There are messages above the window to reveal.
    var hasEarlier = false
    var loadingEarlier = false
    var showEarlier: () -> Void = {}
    /// Gets more messages ready before the reader reaches the top.
    var fetchAhead: () -> Void = {}
    let rpc: RPCClient?
    let bottomInset: CGFloat
    let respond: ((ChatMessage, String) async throws -> Void)?
    let openChanges: (() -> Void)?
    let openFile: OpenChatFile?
    /// Names everything in the list, to scroll to its end. Scrolling goes through a reader rather
    /// than a bound `ScrollPosition`: with one, a tall row coming into view can set the lazy list
    /// measuring back and forth forever, which freezes the app.
    private static let content = "transcript-content"
    /// Whether new content scrolls into view: true at the latest message, false once the reader
    /// takes hold of the list, and true again when they let go at the bottom.
    @State private var following = !TranscriptPreviewFlags.startAtTop
    /// Whether the reader's finger or a fling is moving the list.
    @State private var scrolling = false
    /// Whether the latest message was in view when the reader's last scroll came to rest; away
    /// from it, a button brings it back.
    @State private var atLatest = true
    /// The row at the top when earlier messages were asked for, so they land above it and the
    /// reader keeps their place instead of jumping to the oldest. It lands by estimated heights,
    /// within about a message of where it was.
    @State private var earlierAnchor: String?
    /// The oldest row when earlier messages were asked for; they are here once it isn't.
    @State private var earlierTop: String?

    var body: some View {
      ScrollViewReader { proxy in list(proxy) }
    }
    private func list(_ proxy: ScrollViewProxy) -> some View {
      ScrollView {
        VStack(spacing: 0) {
          // Outside the lazy stack on purpose: a lazy stack guesses the height of rows it hasn't
          // drawn from the first rows it has. A short button as its first row made every guess
          // far too small, so a long chat opened past the end of its content on a blank screen.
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
          LazyVStack(spacing: 0) {
            ForEach(items) { item in
              TranscriptRow(
                item: item, rpc: rpc, respond: respond, openChanges: openChanges,
                openFile: openFile
              )
              .equatable()
            }
          }
        }
        .id(Self.content)
      }
      .defaultScrollAnchor(
        TranscriptPreviewFlags.startAtTop ? .top : .bottom, for: .initialOffset
      )
      // Following, every size change (a streamed line, a new row measuring, the composer)
      // keeps the latest message at the bottom; scrolled back, the top stays where it is, so
      // what is being read doesn't move.
      .defaultScrollAnchor(following ? .bottom : .top, for: .sizeChanges)
      .contentMargins(.bottom, bottomInset, for: .scrollContent)
      // Scrolling back to read puts the keyboard away at once, as it did before.
      .scrollDismissesKeyboard(.immediately)
      // A lazy list places rows it hasn't drawn by estimate. If those estimates shrink after a
      // jump to the end, the view can rest past the end of the content and show nothing; when
      // the list is at rest there, it goes back to the latest message.
      .onScrollGeometryChange(for: Bool.self) { geometry in
        Self.isPastEnd(geometry)
      } action: { _, pastEnd in
        guard pastEnd, !scrolling else { return }
        TranscriptLog.note("past end at rest with \(items.count) rows; returning to the latest")
        following = true
        atLatest = true
        scrollToEnd(proxy)
      }
      .onScrollPhaseChange { old, phase, context in
        scrolling = phase != .idle
        if phase == .interacting {
          following = false
        } else if phase == .idle, old == .interacting || old == .decelerating {
          // Only the reader's own scrolling decides; the scroll view's settling never does.
          // Checked when a scroll comes to rest rather than every frame, which a streaming
          // reply would turn into a redraw per frame.
          following = Self.isAtLatest(context.geometry)
          withAnimation(.easeOut(duration: 0.2)) { atLatest = following }
          // Scrolling back to the top brings earlier messages in.
          if !following {
            if Self.isAtOldest(context.geometry) { revealEarlier() } else { fetchAhead() }
          }
        }
      }
      // While following, new content and a resized composer bring the end into view exactly.
      .onChange(of: items.last) { followLatest(proxy) }
      .onChange(of: items.count) { old, new in
        // A chat that empties while open shows nothing; note it to tell that from a scroll.
        if old > 0, new == 0 { TranscriptLog.note("rows went from \(old) to none") }
        if let anchor = earlierAnchor, new > old, items.first?.id != earlierTop {
          // Older rows arrived above: keep the previously-top row in view rather than settling
          // to the latest.
          earlierAnchor = nil
          // The revealed rows exist only after this update, so it is set again on the next pass.
          let scrollToAnchor = {
            var quiet = Transaction()
            quiet.disablesAnimations = true
            withTransaction(quiet) { proxy.scrollTo(anchor, anchor: .top) }
          }
          scrollToAnchor()
          Task { @MainActor in
            await Task.yield()
            if !scrolling { scrollToAnchor() }
          }
          return
        }
        // Any new rows — the next turn after one finishes, a queued message, or history
        // catching up — land on the latest message once they have measured, over several
        // passes. Re-pinning on every growth (not only large jumps) stops an estimate that
        // shrinks from leaving the list resting past the end showing a blank screen.
        if new > old { settleAtEnd(proxy) }
      }
      // The composer and keyboard resize over a short animation; settle across it so opening the
      // composer re-pins to the latest message instead of resting past the end on a blank screen.
      .onChange(of: bottomInset) { settleAtEnd(proxy) }
      .accessibilityIdentifier("chat-transcript")
      .overlay(alignment: .top) {
        // Messages dissolve into the top edge instead of cutting off hard under the navigation
        // bar, mirroring the fade into the composer at the bottom.
        LinearGradient(
          colors: [AppTheme.surface, AppTheme.surface.opacity(0)],
          startPoint: .top, endPoint: .bottom
        )
        .frame(height: 28).allowsHitTesting(false)
      }
      .overlay(alignment: .bottom) {
        // Only once the reader has scrolled away: while following, a growing reply can be
        // briefly short of the end without needing the button.
        if !following && !atLatest && !items.isEmpty {
          ScrollToLatestButton { jumpToLatest(proxy) }
            .padding(.bottom, bottomInset + 10)
            .transition(.opacity.combined(with: .scale(scale: 0.85)))
        }
      }
      // Opening, rows measure and the composer settles after the first layout.
      .task { settleAtEnd(proxy) }
    }

    private func revealEarlier() {
      // While they load, asking once marks where the reader is; asking again changes nothing.
      guard hasEarlier, !loadingEarlier || earlierAnchor == nil else { return }
      earlierTop = items.first?.id
      // What opens a partly loaded turn changes identity once the rest of it arrives; its
      // messages don't.
      let message = items.first {
        switch $0 {
        case .user, .reply: true
        default: false
        }
      }
      earlierAnchor = (message ?? items.first)?.id
      showEarlier()
    }
    private func followLatest(_ proxy: ScrollViewProxy) {
      guard following, !TranscriptPreviewFlags.startAtTop else { return }
      scrollToEnd(proxy)
      // A row that just appeared is placed by an estimate; once it has measured (the next
      // layout pass, and shortly after for text that lays out late), the end is set again.
      Task { @MainActor in
        await Task.yield()
        if following { scrollToEnd(proxy) }
        try? await Task.sleep(for: .milliseconds(50))
        if following { scrollToEnd(proxy) }
      }
    }
    /// Sets the end again over the next ~0.7 s while rows replace their estimated heights with
    /// measured ones, so a chat lands exactly on its latest message rather than near it.
    private func settleAtEnd(_ proxy: ScrollViewProxy) {
      guard following, !TranscriptPreviewFlags.startAtTop else { return }
      scrollToEnd(proxy)
      Task { @MainActor in
        for delay in [30, 60, 100, 150, 150, 200] {
          try? await Task.sleep(for: .milliseconds(delay))
          guard following else { return }
          scrollToEnd(proxy)
        }
      }
    }
    /// The button: back to the latest message, following it again.
    private func jumpToLatest(_ proxy: ScrollViewProxy) {
      following = true
      withAnimation(.easeOut(duration: 0.2)) { atLatest = true }
      settleAtEnd(proxy)
    }
    private func scrollToEnd(_ proxy: ScrollViewProxy) {
      var quiet = Transaction()
      quiet.disablesAnimations = true
      withTransaction(quiet) { proxy.scrollTo(Self.content, anchor: .bottom) }
    }
    /// Resting beyond the last row by more than a bounce: nothing on screen.
    private static func isPastEnd(_ geometry: ScrollGeometry) -> Bool {
      let end =
        geometry.contentSize.height + geometry.contentInsets.bottom
        - geometry.containerSize.height
      return geometry.contentSize.height > 0 && geometry.contentOffset.y > max(0, end) + 80
    }
    /// At the very top of what is loaded.
    private static func isAtOldest(_ geometry: ScrollGeometry) -> Bool {
      geometry.contentOffset.y + geometry.contentInsets.top < 60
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
    var bottomInset: CGFloat = 0
    var hasEarlier = false
    var loadingEarlier = false
    var loadEarlier: () -> Void = {}
    var respond: ((ChatMessage, String) async throws -> Void)?
    var openChanges: (() -> Void)?
    var openFile: OpenChatFile?
    func makeNSViewController(context: Context) -> MacTranscriptController {
      MacTranscriptController()
    }
    func updateNSViewController(_ controller: MacTranscriptController, context: Context) {
      controller.update(
        ChatTimeline.project(messages, running: running, sending: sending), sessionID: sessionID,
        rpc: rpc,
        respond: respond, openChanges: openChanges, openFile: openFile)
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
          item: item, rpc: rpc, respond: respond,
          resize: { [weak self] change in
            change()
            DispatchQueue.main.async { self?.measure(item.id) }
          }, openChanges: openChanges, openFile: openFile))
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
      openChanges: (() -> Void)? = nil, openFile: OpenChatFile? = nil
    ) {
      _ = view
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
