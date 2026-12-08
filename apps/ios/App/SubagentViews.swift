import SwiftUI
import ZuseCore

/// The agents a turn started, a quiet line each: what it's for and how it's going. Tapping one
/// opens its own conversation. Several fold into a single line once they are done.
struct AgentsView: View {
  let agents: TimelineAgents
  let rpc: RPCClient?
  var resize: RowResize?
  /// Set by a tap. Until then they show while they work.
  @State private var opened: Bool?
  private var open: Bool { opened ?? agents.running }
  private var several: Bool { agents.agents.count > 1 || agents.workflow != nil }
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      if several { header }
      if open || !several {
        ForEach(agents.agents) { AgentRow(agent: $0, rpc: rpc, alone: !several) }
          .padding(.leading, several ? 12 : 0)
      }
    }
    .padding(.vertical, 2)
    .frame(maxWidth: .infinity, alignment: .leading)
  }
  private var header: some View {
    Button {
      if let resize { resize { opened = !open } } else { opened = !open }
    } label: {
      HStack(spacing: 6) {
        if agents.running {
          ShimmerText(text: agents.title, size: 14)
        } else {
          Text(agents.title).foregroundStyle(.secondary)
        }
        if agents.count(.failed) > 0 {
          Text("· \(agents.count(.failed)) failed").foregroundStyle(AppTheme.removed).fixedSize()
        }
        Image(systemName: open ? "chevron.down" : "chevron.right")
          .font(.system(size: 10, weight: .semibold)).foregroundStyle(.tertiary)
        Spacer(minLength: 0)
      }
      .font(.system(size: 14)).lineLimit(1)
      .frame(minHeight: 32).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityValue(open ? "Expanded" : "Collapsed")
    .accessibilityIdentifier("agents-header")
  }
}

/// One agent: how it's going, what it's for and, while it works, what it's doing.
private struct AgentRow: View {
  private struct Feed: Equatable {
    let rpc: ObjectIdentifier?
    let reference: String?
  }
  let agent: TimelineSubagent
  let rpc: RPCClient?
  /// The only one, so it is this line that shows work going on.
  let alone: Bool
  @Environment(\.chatAgent) private var chatAgent
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(SubagentOpener.self) private var opener: SubagentOpener?
  /// The end of its own conversation, while it works.
  @State private var conversation = SubagentConversation(tail: true)
  @State private var following: Task<Void, Never>?
  private var working: Bool { agent.status == .running }
  private var opens: Bool { agent.reference != nil && opener != nil }
  var body: some View {
    Button {
      opener?.agent = agent
    } label: {
      HStack(spacing: 8) {
        mark.frame(width: 14)
        Text(agent.title).fontWeight(.medium).foregroundStyle(.primary.opacity(0.85))
          .layoutPriority(1)
        if agent.status == .failed {
          Text("failed").foregroundStyle(AppTheme.removed).fixedSize()
        } else if agent.status != .done {
          if working, alone {
            ShimmerText(text: detail, size: 14)
          } else {
            Text(detail).foregroundStyle(.secondary)
          }
        }
        if opens, alone {
          Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
            .foregroundStyle(.tertiary)
        }
        Spacer(minLength: 0)
      }
      .font(.system(size: 14)).lineLimit(1)
      .frame(minHeight: 32).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .allowsHitTesting(opens)
    .accessibilityElement(children: .combine)
    .accessibilityLabel("Agent: \(agent.title)")
    .accessibilityValue(detail)
    .accessibilityHint(opens ? "Opens what it did" : "")
    .accessibilityIdentifier("agent-\(agent.id)")
    .onAppear { follow() }
    .onDisappear { following?.cancel() }
    .onChange(of: Feed(rpc: rpc.map(ObjectIdentifier.init), reference: source)) { follow() }
  }
  private var detail: String {
    switch agent.status {
    case .queued: return "Waiting to start"
    case .done: return "Done"
    case .failed: return "Failed"
    case .running:
      return conversation.doing ?? agent.note ?? "Working…"
    }
  }
  /// The agent's logo, breathing while it works.
  @ViewBuilder private var mark: some View {
    let logo = ProviderMark(providerID: agent.provider ?? chatAgent, size: 14)
    switch agent.status {
    case .running:
      logo.foregroundStyle(AppTheme.accent)
        .phaseAnimator(reduceMotion ? [1] : [1, 0.35]) {
          $0.opacity($1)
        } animation: { _ in
          .easeInOut(duration: 0.9)
        }
    case .queued: logo.foregroundStyle(.tertiary)
    case .done: logo.foregroundStyle(.secondary)
    case .failed: logo.foregroundStyle(AppTheme.removed)
    }
  }
  private var source: String? { working ? agent.reference : nil }
  private func follow() {
    following?.cancel()
    following = nil
    guard let rpc, let source else { return }
    following = Task { [conversation] in
      await conversation.follow(source, via: rpc, earlier: false, over: false)
    }
  }
}

/// The agent whose conversation is open. It belongs to the chat rather than the agent's row,
/// which can scroll out of the chat meanwhile.
@MainActor @Observable final class SubagentOpener {
  var agent: TimelineSubagent?
}

extension View {
  /// Agents in this chat open over it.
  func opensSubagents(rpc: RPCClient?) -> some View { modifier(OpensSubagents(rpc: rpc)) }
}

private struct OpensSubagents: ViewModifier {
  let rpc: RPCClient?
  @State private var opener = SubagentOpener()
  func body(content: Content) -> some View {
    @Bindable var opener = opener
    content
      .environment(opener)
      .sheet(item: $opener.agent) { agent in
        SubagentSheet(agent: agent, rpc: rpc)
      }
  }
}

/// What an agent was asked and everything it did, live while it works.
private struct SubagentSheet: View {
  private struct Source: Equatable {
    let rpc: ObjectIdentifier?
    /// Each time more of it is asked for.
    let page: Int
  }
  let agent: TimelineSubagent
  let rpc: RPCClient?
  @Environment(\.dismiss) private var dismiss
  @State private var conversation = SubagentConversation(tail: false)
  @State private var page = 0
  var body: some View {
    NavigationStack {
      Group {
        if conversation.messages.isEmpty {
          empty.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
          TranscriptView(
            messages: conversation.messages, sessionID: agent.reference ?? agent.id, rpc: rpc,
            bottomInset: 24, hasEarlier: conversation.hasEarlier,
            loadingEarlier: conversation.loadingEarlier,
            loadEarlier: {
              conversation.loadingEarlier = true
              page += 1
            })
        }
      }
      .environment(\.askedByAgent, true)
      .background(AppTheme.surface)
      .navigationTitle(agent.title)
      .compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .sheetClose) { SheetCloseButton { dismiss() } }
      }
    }
    .task(id: Source(rpc: rpc.map(ObjectIdentifier.init), page: page)) {
      guard let rpc, let reference = agent.reference else { return }
      await conversation.follow(
        reference, via: rpc, earlier: page > 0, over: agent.status != .running)
    }
    #if os(macOS)
      .frame(minWidth: 560, minHeight: 620)
    #endif
  }
  @ViewBuilder private var empty: some View {
    if rpc == nil {
      ContentUnavailableView(
        "Not connected", systemImage: "wifi.slash",
        description: Text("What this agent did shows here once your computer is connected."))
    } else if conversation.loading {
      ProgressView()
    } else if agent.status == .running {
      ContentUnavailableView(
        "Just started", systemImage: "person.2",
        description: Text("What this agent does will show here."))
    } else {
      ContentUnavailableView(
        "Nothing saved", systemImage: "person.2",
        description: Text("Your computer doesn’t have what this agent did."))
    }
  }
}

/// A subagent's conversation, as its host keeps it.
@MainActor @Observable private final class SubagentConversation {
  private(set) var messages: [ChatMessage] = []
  /// What the agent is doing now.
  private(set) var doing: String?
  private(set) var loading = true
  private(set) var hasEarlier = false
  var loadingEarlier = false
  /// Only as much of the end as `doing` needs.
  @ObservationIgnored private let tail: Bool
  @ObservationIgnored private var transcript = CanonicalTranscript()
  @ObservationIgnored private var showing: Task<Void, Never>?

  init(tail: Bool) { self.tail = tail }

  /// Streams it until cancelled. `over` says the agent has finished.
  func follow(_ id: String, via rpc: RPCClient, earlier: Bool, over: Bool) async {
    var retries = RetryBackoff(maximum: 8)
    var earlier = earlier
    while !Task.isCancelled {
      do {
        var opening = true
        var request = transcript.watch(id, earlier: earlier)
        if tail {
          request["tailLimit"] = .number(2)
          request["tailBytes"] = .number(8 * 1024)
        }
        for try await update in try await rpc.stream("WatchDocMessages", request) {
          try Task.checkCancellation()
          try transcript.apply(update)
          if transcript.isEmpty, update["historyPending"].bool { continue }
          if opening, transcript.isEmpty, over { await readSaved(id, via: rpc) }
          if opening { show(id) } else { showSoon(id) }
          opening = false
        }
      } catch {
        guard !Task.isCancelled else { return }
        if await rpc.isOpen { transcript = CanonicalTranscript() }
      }
      earlier = false
      loadingEarlier = false
      try? await Task.sleep(for: .seconds(max(0.5, retries.nextDelay())))
    }
  }
  /// A finished agent's conversation can be put away as one file.
  private func readSaved(_ id: String, via rpc: RPCClient) async {
    let chat = id.range(of: "--sub--").map { String(id[..<$0.lowerBound]) } ?? id
    guard let text = try? await Attachments.toolBlob("\(chat)/\(id)", rpc: rpc),
      let entries = try? JSONDecoder().decode(JSONValue.self, from: Data(text.utf8)),
      !Task.isCancelled
    else { return }
    try? transcript.apply(.object(["reset": entries]))
  }
  private func show(_ id: String) {
    showing?.cancel()
    showing = nil
    let next = transcript.messages(sessionID: id)
    if tail {
      let now = ChatTimeline.doing(next)
      if now != doing { doing = now }
      return
    }
    if next != messages { messages = next }
    if loading { loading = false }
    if loadingEarlier { loadingEarlier = false }
    if hasEarlier != transcript.hasEarlier { hasEarlier = transcript.hasEarlier }
  }
  /// What arrives in quick succession is shown together.
  private func showSoon(_ id: String) {
    guard showing == nil else { return }
    showing = Task { [weak self] in
      try? await Task.sleep(for: .milliseconds(self?.tail == true ? 500 : 150))
      // A swipe or scroll comes first, unless it goes on and on.
      let held = ContinuousClock.now
      while ScreenMotion.active, ContinuousClock.now - held < .seconds(1) {
        try? await Task.sleep(for: .milliseconds(50))
      }
      guard !Task.isCancelled else { return }
      self?.show(id)
    }
  }
}
