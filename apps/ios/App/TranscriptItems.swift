import SwiftUI
import ZuseCore

/// Runs a change that alters a recycled row's height, so the list can re-measure it in step.
typealias RowResize = (() -> Void) -> Void

/// Screenshot switches for previews: open every activity line, or every step too.
enum TranscriptPreviewFlags {
  #if DEBUG
    static let expandActivity = ProcessInfo.processInfo.arguments.contains("--expand-activity")
    static let expandSteps = ProcessInfo.processInfo.arguments.contains("--expand-steps")
    static let startAtTop = ProcessInfo.processInfo.arguments.contains("--transcript-top")
  #else
    static let expandActivity = false
    static let expandSteps = false
    static let startAtTop = false
  #endif
}

/// The content column every transcript row shares.
private let columnWidth: CGFloat = 720
private let gutter: CGFloat = 20

/// Type sizes the transcript shares, so every row reads as one voice.
private enum TextSize {
  static let body: CGFloat = 16
  static let meta: CGFloat = 14
  static let small: CGFloat = 12.5
  static let mono: CGFloat = 12.5
}

extension EnvironmentValues {
  @Entry var conversationAvatar: InternAvatar?
  /// The agent waits for an answer, which the chat asks for below the transcript.
  @Entry var agentAsking = false
}

/// One transcript row: a message you sent, the agent's work or reply, or an event between them.
struct TimelineItemView: View {
  @Environment(\.conversationAvatar) private var avatar
  let item: TimelineItem
  /// Draws only the end of a long reply.
  var tail: Int?
  let sessionID: String
  let rpc: RPCClient?
  var respond: ((ChatMessage, String) async throws -> Void)?
  var resize: RowResize?
  /// Opens the computer's working changes, when a chat can show them.
  var openChanges: (() -> Void)?
  var openFile: OpenChatFile?
  @Environment(\.settleMessage) private var inheritedSettle
  /// Given by a list whose rows are outside the window's SwiftUI tree.
  var settle: ((String, Bool) -> Void)?
  var body: some View {
    content
      .environment(\.settleMessage, settle ?? inheritedSettle)
      .padding(.horizontal, gutter)
      .frame(maxWidth: columnWidth, alignment: .leading).frame(maxWidth: .infinity)
      // Cells are hosted outside the window's SwiftUI tree, so they route PR links themselves.
      .pullRequestLinks()
      .environment(\.openChatFile, openFile)
      .environment(\.chatFiles, ChatFiles(sessionID: sessionID, rpc: rpc, resize: resize))
  }
  @ViewBuilder private var content: some View {
    switch item {
    case .user(let user): UserMessageView(user: user, rpc: rpc, resize: resize)
    case .reply(let reply): ReplyView(reply: reply, tail: tail)
    case .activity(let activity): ActivityView(activity: activity, rpc: rpc, resize: resize)
    case .agents(let agents): AgentsView(agents: agents, rpc: rpc, resize: resize)
    case .footer(let footer): TurnFooterView(footer: footer, openChanges: openChanges)
    case .notice(let notice): NoticeView(notice: notice)
    case .images(_, let attachments, let sessionID):
      AttachmentRow(attachments: attachments, sessionID: sessionID, rpc: rpc, alignment: .leading)
        .padding(.vertical, 6)
    case .visual(let visual): VisualMessageView(visual: visual).id(visual.id)
    case .detail(let message):
      MessageDetails(
        message: message,
        respond: respond.map { callback in { text in try await callback(message, text) } }
      )
      .font(.subheadline)
      .disclosureGroupStyle(TranscriptDisclosureStyle())
      .frame(maxWidth: .infinity, alignment: .leading)
      .padding(.vertical, 6)
    case .waiting(_, let since):
      if avatar == nil { LiveLine(title: "Thinking…", since: since).padding(.vertical, 6) }
    case .starting(.line(let title)):
      LiveLine(title: title, since: nil).padding(.vertical, 6)
    case .starting(.steps(let progress, let since)):
      CloudStartupSteps(progress: progress, since: since).padding(.vertical, 8)
    }
  }
}

// MARK: - Your messages

private struct UserMessageView: View {
  @Environment(\.conversationAvatar) private var avatar
  let user: TimelineUser
  let rpc: RPCClient?
  var resize: RowResize?
  @Environment(\.askedByAgent) private var askedByAgent
  @State private var showsAll = false
  /// Pasted logs and long prompts fold so one message can't fill the screen.
  private var folds: Bool { user.text.count > 900 || user.text.filter { $0 == "\n" }.count > 14 }
  /// Inline Markdown only (`code`, emphasis, links), keeping your line breaks as typed.
  private var styledText: AttributedString {
    (try? AttributedString(
      markdown: user.text,
      options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)))
      ?? AttributedString(user.text)
  }
  @ViewBuilder var body: some View {
    if let report = user.report {
      Text(report).font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
    } else {
      message
    }
  }
  private var message: some View {
    VStack(alignment: .trailing, spacing: 6) {
      if MessageBadgeRow.shows(user) { MessageBadgeRow(user: user) }
      if !user.attachments.isEmpty {
        AttachmentRow(
          attachments: user.attachments, sessionID: user.sessionID, rpc: rpc, alignment: .trailing)
      }
      if !user.text.isEmpty {
        VStack(alignment: .leading, spacing: 6) {
          Text(styledText)
            .font(.system(size: TextSize.body))
            .lineSpacing(3)
            .lineLimit(folds && !showsAll ? 12 : nil)
            .textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
          if folds {
            Button(showsAll ? "Show less" : "Show more") {
              if let resize { resize { showsAll.toggle() } } else { showsAll.toggle() }
            }
            .font(.system(size: TextSize.meta, weight: .semibold)).opacity(0.8)
            .buttonStyle(.plain)
          }
        }
        .foregroundStyle(
          askedByAgent
            ? Color.primary : (avatar == nil ? AppTheme.userBubbleText : AppTheme.surface)
        )
        .tint(avatar == nil || askedByAgent ? AppTheme.accent : AppTheme.surface)
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background {
          if askedByAgent {
            RoundedRectangle(cornerRadius: 18, style: .continuous).fill(AppTheme.bubble)
          } else if avatar != nil {
            RoundedRectangle(cornerRadius: 17).fill(Color.primary)
          } else {
            UserBubbleBackground()
          }
        }
        .contextMenu {
          Button("Copy", systemImage: "doc.on.doc") { NativePlatform.copy(user.text) }
          ShareLink(item: user.text)
        }
        .opacity(user.sending ? 0.6 : 1)
        .accessibilityValue(user.sending ? "Sending" : "")
      }
      if !user.files.isEmpty {
        Label(user.files, systemImage: "doc")
          .font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
      }
      if let ended = user.ended { EndedMessageNote(ended: ended) }
      if let note = user.note {
        Text(note).font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
          .multilineTextAlignment(.trailing)
      }
    }
    .frame(maxWidth: .infinity, alignment: .trailing)
    .padding(.leading, 56)
    .padding(.top, avatar == nil ? 24 : 12).padding(.bottom, 8)
    .accessibilityElement(children: .contain)
  }
}

/// Under a message that never ran: its files, why, what to quote about it, and what to do.
private struct EndedMessageNote: View {
  @Environment(\.settleMessage) private var settle
  let ended: TimelineUser.Ended
  var body: some View {
    VStack(alignment: .trailing, spacing: 4) {
      if !ended.files.isEmpty { Label(ended.files, systemImage: "doc") }
      Text(ended.reason)
      Text(ended.reference).foregroundStyle(.tertiary).textSelection(.enabled)
      if let settle, ended.canRetry || ended.canDismiss {
        HStack(spacing: 16) {
          if ended.canDismiss {
            Button("Dismiss") { settle(ended.messageID, false) }
          }
          if ended.canRetry {
            Button("Retry") { settle(ended.messageID, true) }.fontWeight(.semibold)
          }
        }
        .buttonStyle(.borderless).padding(.top, 2)
      }
    }
    .font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
    .multilineTextAlignment(.trailing)
  }
}

/// Your message's bubble: one flat lime tint, no edge or glow. Text stays 12:1 or better.
struct UserBubbleBackground: View {
  var radius: CGFloat = 18
  @Environment(\.colorScheme) private var colorScheme
  var body: some View {
    RoundedRectangle(cornerRadius: radius, style: .continuous)
      .fill(
        colorScheme == .dark
          ? AppTheme.lime.opacity(0.2)
          : Color(red: 222 / 255, green: 244 / 255, blue: 180 / 255))
  }
}

/// Thumbnails and file pills, wrapping onto more rows when needed.
private struct AttachmentRow: View {
  let attachments: [TimelineAttachment]
  let sessionID: String
  let rpc: RPCClient?
  let alignment: HorizontalAlignment
  var body: some View {
    let images = attachments.filter(\.isImage)
    let files = attachments.filter { !$0.isImage }
    VStack(alignment: alignment, spacing: 6) {
      if !images.isEmpty {
        WrappingRow(spacing: 6, trailing: alignment == .trailing) {
          ForEach(images) { attachment in
            AttachmentView(
              attachment: attachment, sessionID: sessionID, rpc: rpc, large: images.count == 1)
          }
        }
      }
      ForEach(files) { attachment in
        AttachmentView(attachment: attachment, sessionID: sessionID, rpc: rpc)
      }
    }
    .frame(maxWidth: .infinity, alignment: alignment == .trailing ? .trailing : .leading)
  }
}

/// A flow layout: children left to right (or right to left), wrapping at the edge.
struct WrappingRow: Layout {
  var spacing: CGFloat
  var trailing: Bool
  func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
    let rows = arrange(proposal.width ?? .infinity, subviews)
    let height = rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(0, rows.count - 1))
    let width = rows.map(\.width).max() ?? 0
    return CGSize(width: proposal.width ?? width, height: height)
  }
  func placeSubviews(
    in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()
  ) {
    var y = bounds.minY
    for row in arrange(bounds.width, subviews) {
      var x = trailing ? bounds.maxX - row.width : bounds.minX
      for index in row.indices {
        let size = subviews[index].sizeThatFits(.unspecified)
        subviews[index].place(at: CGPoint(x: x, y: y), proposal: .unspecified)
        x += size.width + spacing
      }
      y += row.height + spacing
    }
  }
  private struct Row {
    var indices: [Int] = []
    var width: CGFloat = 0
    var height: CGFloat = 0
  }
  private func arrange(_ width: CGFloat, _ subviews: Subviews) -> [Row] {
    var rows: [Row] = [Row()]
    for index in subviews.indices {
      let size = subviews[index].sizeThatFits(.unspecified)
      if !rows[rows.count - 1].indices.isEmpty,
        rows[rows.count - 1].width + spacing + size.width > width
      {
        rows.append(Row())
      }
      var row = rows[rows.count - 1]
      row.width += (row.indices.isEmpty ? 0 : spacing) + size.width
      row.height = max(row.height, size.height)
      row.indices.append(index)
      rows[rows.count - 1] = row
    }
    return rows.filter { !$0.indices.isEmpty }
  }
}

// MARK: - The agent's reply

/// Intern replies use the same selectable Markdown inside a soft bubble.
private struct ReplyView: View {
  @Environment(\.conversationAvatar) private var avatar
  let reply: TimelineReply
  let tail: Int?
  var body: some View {
    let text = ChatMarkdown(text: reply.text, size: .reply, tail: tail)
      .padding(.horizontal, avatar == nil ? 0 : 14)
      .padding(.vertical, avatar == nil ? 0 : 9)
      .background {
        if avatar != nil { RoundedRectangle(cornerRadius: 17).fill(Color.primary.opacity(0.075)) }
      }
      .frame(maxWidth: .infinity, alignment: .leading)
      .padding(.top, 6).padding(.bottom, 2)
    #if os(iOS)
      // Holding down on the text selects it.
      text
    #else
      text.contextMenu {
        Button("Copy", systemImage: "doc.on.doc") { NativePlatform.copy(reply.text) }
        ShareLink(item: reply.text)
      }
    #endif
  }
}

/// How a settled turn ends: the files it changed, then quiet actions and how long it took.
private struct TurnFooterView: View {
  let footer: TimelineFooter
  var openChanges: (() -> Void)?
  var body: some View {
    VStack(alignment: .leading, spacing: 8) {
      if !footer.changes.isEmpty {
        ChangesCard(footer: footer, open: openChanges)
          .padding(.top, 4)
      }
      HStack(spacing: 0) {
        if !footer.text.isEmpty {
          CopyButton(label: "Copy reply", size: 12, tone: .tertiary) {
            NativePlatform.copy(footer.text)
          }
          ShareLink(item: footer.text) {
            Image(systemName: "square.and.arrow.up")
              .font(.system(size: 12, weight: .medium)).foregroundStyle(.tertiary)
              .frame(width: 30, height: 30).contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel("Share reply")
        }
        if let meta {
          Text(meta)
            .font(.system(size: 12)).monospacedDigit()
            .foregroundStyle(.secondary)
            .lineLimit(1)
            .padding(.leading, footer.text.isEmpty ? 0 : 6)
        }
        Spacer(minLength: 0)
      }
      .padding(.leading, footer.text.isEmpty ? 0 : -7)
    }
    .padding(.top, 2).padding(.bottom, 14)
    .accessibilityElement(children: .contain)
  }
  /// "Worked for 17s · 9:41 AM".
  private var meta: String? {
    let time = footer.finishedAt.map { $0.formatted(date: .omitted, time: .shortened) }
    let parts = [footer.worked, time].compactMap { $0 }
    return parts.isEmpty ? nil : parts.joined(separator: " · ")
  }
}

/// "calc.py  +5 −1" or "3 files  +12 −4", opening the computer's changes.
private struct ChangesCard: View {
  let footer: TimelineFooter
  var open: (() -> Void)?
  private let listLimit = 4
  var body: some View {
    Button {
      open?()
    } label: {
      VStack(alignment: .leading, spacing: 0) {
        HStack(spacing: 8) {
          Image(systemName: "doc.text").font(.system(size: 12, weight: .medium))
            .foregroundStyle(.secondary)
          Text(title).font(.system(size: 13.5, weight: .medium)).foregroundStyle(.primary)
            .lineLimit(1).truncationMode(.middle)
          LineCounts(additions: footer.additions, deletions: footer.deletions)
          if open != nil {
            Spacer(minLength: 4)
            Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold))
              .foregroundStyle(.tertiary)
          }
        }
        .padding(.horizontal, 12).frame(minHeight: 34)
        if footer.changes.count > 1 {
          Rectangle().fill(AppTheme.hairline).frame(height: 1)
          VStack(alignment: .leading, spacing: 0) {
            ForEach(footer.changes.prefix(listLimit), id: \.path) { change in
              HStack(spacing: 8) {
                Text(ToolPresentation.fileName(change.path))
                  .font(.system(size: TextSize.mono, design: .monospaced)).foregroundStyle(
                    .secondary
                  )
                  .lineLimit(1).truncationMode(.middle)
                Spacer(minLength: 8)
                LineCounts(additions: change.additions, deletions: change.deletions, size: 11.5)
              }
              .frame(minHeight: 26)
            }
            if footer.changes.count > listLimit {
              Text("\(footer.changes.count - listLimit) more")
                .font(.system(size: 12)).foregroundStyle(.tertiary).frame(minHeight: 24)
            }
          }
          .padding(.horizontal, 12).padding(.vertical, 4)
        }
      }
      .frame(maxWidth: footer.changes.count > 1 ? 420 : nil, alignment: .leading)
      .fixedSize(horizontal: footer.changes.count == 1, vertical: false)
      .background(
        Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12, style: .continuous)
      )
      .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
    .buttonStyle(.plain)
    // Without a computer to ask, the card still reads normally; it just doesn't open anything.
    .allowsHitTesting(open != nil)
    .accessibilityElement(children: .combine)
    .accessibilityLabel(
      "\(title), \(footer.additions) lines added, \(footer.deletions) removed"
    )
    .accessibilityHint(open == nil ? "" : "Opens the changes")
    .accessibilityIdentifier("turn-changes")
  }
  private var title: String {
    footer.changes.count == 1
      ? ToolPresentation.fileName(footer.changes[0].path)
      : "\(footer.changes.count) files changed"
  }
}

/// "+5 −1" in the diff colours.
private struct LineCounts: View {
  let additions: Int
  let deletions: Int
  var size: CGFloat = 12.5
  var body: some View {
    HStack(spacing: 4) {
      Text("+\(additions)").foregroundStyle(AppTheme.added)
      Text("−\(deletions)").foregroundStyle(AppTheme.removed)
    }
    .font(.system(size: size, weight: .medium, design: .monospaced))
    .lineLimit(1).fixedSize()
  }
}

/// "12s", ticking.
private struct Elapsed: View {
  let since: Date
  var body: some View {
    TimelineView(.periodic(from: .now, by: 1)) { context in
      Text(
        ToolPresentation.duration(
          milliseconds: max(0, Int(context.date.timeIntervalSince(since) * 1000)))
      )
      .font(.system(size: 13)).monospacedDigit()
    }
  }
}

/// A running turn's one line: a spinner, what it's doing with a soft shimmer, and a timer.
private struct LiveLine: View {
  let title: String
  let since: Date?
  var body: some View {
    HStack(spacing: 8) {
      ProgressView().controlSize(.mini).frame(width: 14)
      ShimmerText(text: title, size: TextSize.meta)
        .lineLimit(1).truncationMode(.middle)
        .layoutPriority(1)
      if let since { Elapsed(since: since).foregroundStyle(.tertiary).fixedSize() }
      Spacer(minLength: 0)
    }
    .frame(minHeight: 32)
    .frame(maxWidth: .infinity, alignment: .leading)
    .accessibilityElement(children: .combine)
  }
}

/// A new cloud chat's machine and agent getting ready, where the reply will appear.
private struct CloudStartupSteps: View {
  let progress: CloudStartupProgress
  let since: Date
  @Environment(\.retryCloudStart) private var retry
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      ForEach(progress.steps) { step in
        HStack(spacing: 10) {
          glyph(step.state).frame(width: 16)
          if step.state == .active {
            Text(step.title).font(.system(size: TextSize.meta, weight: .medium)).lineLimit(1)
            Elapsed(since: since).foregroundStyle(.secondary).fixedSize()
          } else {
            Text(step.title).font(.system(size: TextSize.meta)).lineLimit(1)
              .foregroundStyle(tone(step.state))
          }
          Spacer(minLength: 0)
        }
        .frame(minHeight: 30)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(step.title)
        .accessibilityValue(label(step.state))
      }
      if let failure = progress.failure {
        VStack(alignment: .leading, spacing: 10) {
          Text(failure).font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
          if let retry, progress.retry != nil {
            Button("Try again", action: retry)
              .font(.system(size: TextSize.meta, weight: .semibold)).buttonStyle(.bordered)
              .buttonBorderShape(.capsule).tint(.primary)
              .accessibilityIdentifier("cloud-start-retry")
          }
        }
        .padding(.top, 8)
      } else {
        // A slow start says it is safe to leave: the cloud carries on by itself.
        TimelineView(.periodic(from: since, by: 5)) { context in
          if context.date.timeIntervalSince(since) >= 45 {
            Text("Taking a little longer. You can leave, and it will keep going.")
              .font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
              .fixedSize(horizontal: false, vertical: true)
              .padding(.top, 8)
          }
        }
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .animation(.easeOut(duration: 0.25), value: progress)
    .accessibilityIdentifier("cloud-starting")
  }
  @ViewBuilder private func glyph(_ state: CloudStartupProgress.StepState) -> some View {
    switch state {
    case .done:
      Image(systemName: "checkmark").font(.system(size: 11, weight: .bold))
        .foregroundStyle(AppTheme.accent)
    case .active: ProgressView().controlSize(.mini)
    case .pending:
      Circle().strokeBorder(Color.primary.opacity(0.18), lineWidth: 1.5)
        .frame(width: 11, height: 11)
    case .failed:
      Image(systemName: "exclamationmark.circle.fill").font(.system(size: 13))
        .foregroundStyle(AppTheme.removed)
    }
  }
  private func tone(_ state: CloudStartupProgress.StepState) -> AnyShapeStyle {
    switch state {
    case .failed: AnyShapeStyle(.primary)
    case .pending: AnyShapeStyle(.tertiary)
    case .done, .active: AnyShapeStyle(.secondary)
    }
  }
  private func label(_ state: CloudStartupProgress.StepState) -> String {
    switch state {
    case .done: "Done"
    case .active: "In progress"
    case .pending: "Waiting"
    case .failed: "Failed"
    }
  }
}

extension EnvironmentValues {
  /// Starts the open cloud chat's machine again after it failed.
  @Entry var retryCloudStart: (() -> Void)?
  /// Retries a message that never ran, or with `false` stops offering to.
  @Entry var settleMessage: ((String, Bool) -> Void)?
  /// The chat is between agents: what was asked in it didn't come from you.
  @Entry var askedByAgent = false
  /// The agent working in this chat ("claude-code", "codex").
  @Entry var chatAgent = ""
}

/// Muted text with a band of light passing over it; still when motion is reduced.
struct ShimmerText: View {
  let text: String
  let size: CGFloat
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  var body: some View {
    let base = Text(text).font(.system(size: size))
    if reduceMotion {
      base.foregroundStyle(.secondary)
    } else {
      base.foregroundStyle(.tertiary)
        .overlay {
          TimelineView(.animation(minimumInterval: 1 / 30)) { context in
            let period = 1.8
            let phase =
              context.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: period)
              / period
            base.foregroundStyle(.primary)
              .mask {
                GeometryReader { geometry in
                  let band = max(48, geometry.size.width * 0.4)
                  LinearGradient(
                    colors: [.clear, .black, .clear], startPoint: .leading, endPoint: .trailing
                  )
                  .frame(width: band)
                  .offset(x: -band + (geometry.size.width + band) * phase)
                }
              }
          }
        }
    }
  }
}

// MARK: - Events

private struct NoticeView: View {
  let notice: TimelineNotice
  var body: some View {
    switch notice.kind {
    case .error:
      HStack(alignment: .firstTextBaseline, spacing: 9) {
        Image(systemName: "exclamationmark.circle.fill")
          .font(.system(size: 13)).foregroundStyle(AppTheme.removed)
        Text(notice.title).font(.system(size: TextSize.meta)).foregroundStyle(.secondary)
          .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        Spacer(minLength: 0)
      }
      .padding(.horizontal, 12).padding(.vertical, 10)
      .background(
        AppTheme.removed.opacity(0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous)
      )
      .padding(.vertical, 6)
      .contextMenu {
        Button("Copy", systemImage: "doc.on.doc") { NativePlatform.copy(notice.title) }
      }
      .accessibilityElement(children: .combine)
      .accessibilityLabel("Error, \(notice.title)")
    case .stopped:
      Label(notice.title, systemImage: "stop.circle")
        .font(.system(size: 13)).foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading).padding(.vertical, 6)
    case .modelSwitch, .fork:
      HStack(spacing: 10) {
        rule
        VStack(spacing: 1) {
          Text(notice.title).font(.system(size: 12, weight: .medium))
          if let detail = notice.detail {
            Text(detail).font(.system(size: 12)).foregroundStyle(.tertiary)
          }
        }
        .multilineTextAlignment(.center).foregroundStyle(.secondary)
        .layoutPriority(1)
        rule
      }
      .padding(.vertical, 12)
      .accessibilityElement(children: .combine)
    case .info:
      HStack(spacing: 10) {
        Image(systemName: "sparkles.rectangle.stack").foregroundStyle(.secondary)
        VStack(alignment: .leading, spacing: 2) {
          Text(notice.title).font(.system(size: TextSize.meta, weight: .medium))
          if let detail = notice.detail {
            Text(detail).font(.system(size: 13)).foregroundStyle(.secondary)
          }
        }
        Spacer(minLength: 0)
      }
      .padding(12)
      .background(
        AppTheme.codeBackground, in: RoundedRectangle(cornerRadius: 12, style: .continuous)
      )
      .padding(.vertical, 6)
    }
  }
  private var rule: some View {
    Rectangle().fill(AppTheme.hairline).frame(height: 1)
  }
}

// MARK: - The agent's work

/// One quiet line per turn ("Read 2 files · edited calc.py · ran 2 commands") that opens onto a
/// timeline of every step. A running turn shows one live line instead.
struct ActivityView: View {
  @Environment(\.conversationAvatar) private var avatar
  let activity: TimelineActivity
  let rpc: RPCClient?
  var resize: RowResize?
  /// Set only by a tap; work stays folded until you open it, running or not.
  @State private var expanded = TranscriptPreviewFlags.expandActivity
  @State private var showsEarlier = false
  private var expandable: Bool { !activity.steps.isEmpty }
  /// Nil when an Intern has finished nothing here: its face says what it is doing now.
  private var title: String? { avatar == nil ? activity.title : activity.finished }
  /// Long turns open on their latest steps.
  private let recentLimit = 10
  private var hiddenCount: Int {
    showsEarlier ? 0 : max(0, activity.steps.count - recentLimit)
  }
  var body: some View {
    if let title { work(title) }
  }
  private func work(_ title: String) -> some View {
    VStack(alignment: .leading, spacing: 0) {
      header(title)
      if expanded && expandable {
        let shown = Array(activity.steps.suffix(activity.steps.count - hiddenCount))
        VStack(alignment: .leading, spacing: 0) {
          if hiddenCount > 0 {
            Button {
              change { showsEarlier = true }
            } label: {
              Text("Show \(hiddenCount) earlier \(hiddenCount == 1 ? "step" : "steps")")
                .font(.system(size: 13, weight: .medium)).foregroundStyle(.secondary)
                .frame(minHeight: 30).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .padding(.leading, StepRow.textInset)
          }
          ForEach(Array(shown.enumerated()), id: \.element.id) { index, step in
            StepRow(
              step: step, first: index == 0 && hiddenCount == 0, last: index == shown.count - 1,
              rpc: rpc, resize: resize)
          }
        }
        .padding(.top, 2).padding(.bottom, 8)
      }
    }
    .padding(.vertical, 2)
    .frame(maxWidth: .infinity, alignment: .leading)
  }
  private func header(_ title: String) -> some View {
    Button {
      guard expandable else { return }
      change { expanded.toggle() }
    } label: {
      HStack(spacing: 6) {
        if activity.live && avatar == nil {
          LiveLine(title: activity.liveTitle, since: activity.startedAt)
            .fixedSize(horizontal: false, vertical: true)
        } else {
          // One flowing line (two at most), so failures and the chevron stay with the words.
          summary(title)
            .font(.system(size: TextSize.meta))
            .lineLimit(2)
            .fixedSize(horizontal: false, vertical: true)
          Spacer(minLength: 0)
        }
      }
      .frame(minHeight: 32).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .disabled(!expandable)
    .accessibilityLabel(title)
    .accessibilityValue(expandable ? (expanded ? "Expanded" : "Collapsed") : "")
    .accessibilityHint(expandable ? "Shows each step" : "")
    .accessibilityIdentifier("tool-group-\(activity.id)")
  }
  private func summary(_ title: String) -> Text {
    var text = Text(title).foregroundStyle(.secondary)
    if activity.failedCount > 0 {
      text = text + Text(" · \(activity.failedCount) failed").foregroundStyle(AppTheme.removed)
    }
    if expandable {
      text =
        text + Text("\u{00A0}\u{00A0}\u{2060}")
        + Text(Image(systemName: expanded ? "chevron.down" : "chevron.right"))
        .font(.system(size: 10, weight: .semibold)).foregroundStyle(.tertiary)
    }
    return text
  }
  private func change(_ update: () -> Void) {
    if let resize {
      resize(update)
    } else {
      var transaction = Transaction(animation: nil)
      transaction.disablesAnimations = true
      withTransaction(transaction, update)
    }
  }
}

/// One step on the activity timeline: a glyph on a hairline rail, a verb and its target. Tool
/// calls open onto their output; edits show their diff straight away.
private struct StepRow: View {
  init(
    step: TimelineStep, first: Bool, last: Bool, rpc: RPCClient?, resize: RowResize? = nil
  ) {
    summary = step
    self.first = first
    self.last = last
    self.rpc = rpc
    self.resize = resize
  }
  private struct DetailRequest: Equatable {
    let rpc: ObjectIdentifier?
    let content: JSONValue
  }
  /// The step as the chat loaded it.
  private let summary: TimelineStep
  let first: Bool
  let last: Bool
  let rpc: RPCClient?
  var resize: RowResize?
  @State private var expanded = TranscriptPreviewFlags.expandSteps
  /// The rest of a step that loaded in short, once it has been opened.
  @State private var detail: JSONValue?
  @State private var detailError: String?
  private var step: TimelineStep {
    guard summary.summarized, let detail else { return summary }
    return summary.detailed(detail)
  }
  /// Where step text starts: past the glyph column.
  static let textInset: CGFloat = 26
  private static let glyph: CGFloat = 16
  private static let lineHeight: CGFloat = 26
  var body: some View {
    HStack(alignment: .top, spacing: 0) {
      Color.clear.frame(width: Self.textInset, height: 1)
      VStack(alignment: .leading, spacing: 6) {
        content
      }
      .padding(.bottom, last ? 0 : 4)
    }
    .background(alignment: .topLeading) { rail }
    .overlay(alignment: .topLeading) { glyph }
    // A step that changed (an agent given more to do) is read again.
    .onChange(of: summary.message.content) { detail = nil }
  }
  /// A hairline joining the glyphs, broken around each one. Rows touch, so it runs unbroken
  /// from the first step to the last.
  private var rail: some View {
    GeometryReader { geometry in
      let x = Self.glyph / 2
      let middle = Self.lineHeight / 2
      Path { path in
        if !first {
          path.move(to: CGPoint(x: x, y: 0))
          path.addLine(to: CGPoint(x: x, y: middle - 9))
        }
        if !last {
          path.move(to: CGPoint(x: x, y: middle + 9))
          path.addLine(to: CGPoint(x: x, y: geometry.size.height))
        }
      }
      .stroke(AppTheme.hairline, lineWidth: 1)
    }
    .accessibilityHidden(true)
  }
  private var glyph: some View {
    Group {
      if step.running {
        ProgressView().controlSize(.mini)
      } else {
        Image(systemName: symbol)
          .font(.system(size: 11, weight: .medium))
          .foregroundStyle(step.failed ? AppTheme.removed : Color.secondary)
      }
    }
    .frame(width: Self.glyph, height: Self.lineHeight)
    .accessibilityHidden(true)
  }
  private var symbol: String {
    switch step.kind {
    case .thinking: "brain"
    case .narration: "text.bubble"
    case .tool: step.tool.symbol
    }
  }
  @ViewBuilder private var content: some View {
    switch step.kind {
    case .narration:
      ChatMarkdown(text: step.text, size: .compact)
        .foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 4)
    case .thinking:
      // Reasoning reads as an aside: italic, muted, no box.
      Button {
        toggle()
      } label: {
        Text(
          step.redacted
            ? "Reasoning is private." : step.text.trimmingCharacters(in: .whitespacesAndNewlines)
        )
        .font(.system(size: 14)).italic()
        .foregroundStyle(.secondary)
        .lineSpacing(2)
        .lineLimit(expanded ? nil : 3)
        .multilineTextAlignment(.leading)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 4)
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityLabel("Reasoning")
      .accessibilityValue(step.redacted ? "Private" : step.text)
      .accessibilityIdentifier("activity-\(step.id)")
    case .tool:
      let tool = step.tool
      line(label: tool.label, detail: shortPath(tool))
      if showsDiff {
        EditCard(step: step, rpc: rpc, resize: resize, open: expanded)
      } else if expanded {
        if step.summarized {
          loadingDetail
        } else {
          ToolDetailView(step: step, rpc: rpc, resize: resize)
        }
      }
    }
  }
  private var loadingDetail: some View {
    Group {
      if let detailError {
        Text(detailError).font(.system(size: 12)).foregroundStyle(.secondary)
      } else {
        ProgressView().controlSize(.small)
      }
    }
    .padding(12)
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(AppTheme.codeBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    .padding(.bottom, 4)
    // Again on a new connection, for a step opened while there was none, and if it changes.
    .task(id: DetailRequest(rpc: rpc.map(ObjectIdentifier.init), content: summary.message.content))
    { await loadDetail() }
  }
  private func loadDetail() async {
    guard let rpc else {
      detailError = "Connect to your computer to see this step."
      return
    }
    detailError = nil
    do {
      let part = try await MessagePart.read(summary.message, rpc: rpc)
      guard !Task.isCancelled else { return }
      change { detail = part }
    } catch {
      guard !Task.isCancelled else { return }
      change { detailError = "Couldn’t load this step: \(error.localizedDescription)" }
    }
  }
  private func change(_ update: () -> Void) {
    if let resize { resize(update) } else { update() }
  }
  /// Edits show their change inline, like a code review.
  private var showsDiff: Bool {
    guard step.kind == .tool, !step.failed else { return false }
    let category = step.tool.category
    return (category == .edit || category == .write)
      && (step.diff != nil || (step.diffRef != nil && rpc != nil))
  }
  private func toggle() {
    change { expanded.toggle() }
  }
  /// Absolute paths keep their last two parts in the row; the full path shows when expanded.
  private func shortPath(_ tool: ToolStep) -> String {
    guard [.read, .write, .edit].contains(tool.category), tool.detail.hasPrefix("/") else {
      return tool.detail
    }
    let parts = tool.detail.split(separator: "/")
    return parts.count > 2 ? parts.suffix(2).joined(separator: "/") : tool.detail
  }
  private func line(label: String, detail: String) -> some View {
    Button {
      toggle()
    } label: {
      HStack(alignment: .firstTextBaseline, spacing: 6) {
        Text(label).font(.system(size: 13.5, weight: .medium)).foregroundStyle(.secondary)
          .lineLimit(1).layoutPriority(1)
        if !detail.isEmpty {
          Text(detail)
            .font(.system(size: TextSize.mono, design: .monospaced))
            .foregroundStyle(.secondary.opacity(0.85))
            .lineLimit(1).truncationMode(.middle)
        }
        if step.additions > 0 || step.deletions > 0 {
          LineCounts(additions: step.additions, deletions: step.deletions, size: 11.5)
        }
        if step.failed {
          Text("failed").font(.system(size: 12, weight: .medium))
            .foregroundStyle(AppTheme.removed).fixedSize()
        }
        Spacer(minLength: 0)
      }
      .frame(minHeight: Self.lineHeight).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel(
      [label, detail, step.failed ? "failed" : ""].filter { !$0.isEmpty }
        .joined(separator: ", ")
    )
    .accessibilityValue(expanded ? "Expanded" : "Collapsed")
    .accessibilityIdentifier("activity-\(step.id)")
  }
}

/// An edit as a small review card: the file, its line counts and the changed lines.
private struct EditCard: View {
  let step: TimelineStep
  let rpc: RPCClient?
  var resize: RowResize?
  /// The step was opened, so the whole change shows.
  var open: Bool
  @State private var fetched: [TimelineDiff]?
  @State private var failed = false
  @State private var showsAll = false
  private let previewLines = 8
  var body: some View {
    let diffs = step.diff.map { [$0] } ?? fetched ?? []
    VStack(alignment: .leading, spacing: 0) {
      if diffs.isEmpty {
        if failed || (step.diffRef == nil && step.diff == nil) || rpc == nil {
          Text("Couldn't load the change").font(.system(size: 13))
            .foregroundStyle(.secondary).padding(12)
        } else {
          ProgressView().controlSize(.small).padding(12)
        }
      }
      ForEach(Array(diffs.enumerated()), id: \.offset) { index, diff in
        if index > 0 { Rectangle().fill(AppTheme.hairline).frame(height: 1) }
        lines(diff)
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(AppTheme.codeBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    .overlay(
      RoundedRectangle(cornerRadius: 10, style: .continuous)
        .strokeBorder(AppTheme.hairline, lineWidth: 1)
    )
    .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    .padding(.bottom, 4)
    // Restarts when the reference arrives, for steps opened while the edit was running.
    .task(id: step.id + (step.diffRef ?? "")) { await load() }
  }
  private func lines(_ diff: TimelineDiff) -> some View {
    let all = diff.lines(context: 1)
    let limit = open || showsAll ? 200 : previewLines
    return VStack(alignment: .leading, spacing: 0) {
      VStack(alignment: .leading, spacing: 0) {
        ForEach(all.prefix(limit)) { line in
          DiffRow(line: line)
        }
      }
      .padding(.vertical, 6)
      if all.count > limit {
        Button {
          if let resize { resize { showsAll = true } } else { showsAll = true }
        } label: {
          Text("Show \(all.count - limit) more \(all.count - limit == 1 ? "line" : "lines")")
            .font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12).frame(minHeight: 30)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay(alignment: .top) { Rectangle().fill(AppTheme.hairline).frame(height: 1) }
      }
    }
    .textSelection(.enabled)
  }
  private func load() async {
    guard step.diff == nil, fetched == nil, let reference = step.diffRef, let rpc else { return }
    failed = false
    do {
      let decoded = TimelineDiff.decode(try await Attachments.toolBlob(reference, rpc: rpc))
      guard !decoded.isEmpty else { throw ClientError("The change was empty.") }
      if let resize { resize { fetched = decoded } } else { fetched = decoded }
    } catch is CancellationError {
    } catch {
      if let resize { resize { failed = true } } else { failed = true }
    }
  }
}

/// One line of a diff: a sign column and the text, tinted when it changed.
private struct DiffRow: View {
  let line: DiffLine
  var body: some View {
    HStack(alignment: .top, spacing: 8) {
      Text(marker).foregroundStyle(tint).frame(width: 8)
      Text(line.text.isEmpty ? " " : line.text)
        .foregroundStyle(line.kind == .addition || line.kind == .deletion ? .primary : .secondary)
        .fixedSize(horizontal: false, vertical: true)
      Spacer(minLength: 0)
    }
    .font(.system(size: 11.5, design: .monospaced))
    .lineSpacing(1)
    .padding(.horizontal, 10).padding(.vertical, 1.5)
    .background(background.padding(.vertical, -0.5))
  }
  private var marker: String {
    switch line.kind {
    case .addition: "+"
    case .deletion: "−"
    case .header: "⋯"
    default: " "
    }
  }
  private var tint: Color {
    switch line.kind {
    case .addition: AppTheme.added
    case .deletion: AppTheme.removed
    default: .secondary
    }
  }
  private var background: Color {
    switch line.kind {
    case .addition: AppTheme.added.opacity(0.1)
    case .deletion: AppTheme.removed.opacity(0.09)
    default: .clear
    }
  }
}

/// What a tool call did: the invocation, then its output or checklist, in one restrained card.
private struct ToolDetailView: View {
  let step: TimelineStep
  let rpc: RPCClient?
  var resize: RowResize?
  @State private var output: String?
  @State private var outputTotal: Int?
  @State private var outputError: String?
  @State private var showsAllOutput = false
  private let outputLines = 24
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      if showsInvocation {
        let invocation = step.invocation
        Text(step.tool.category == .command ? "$ " + invocation : invocation)
          .font(.system(size: 12, design: .monospaced))
          .foregroundStyle(.primary.opacity(0.85))
          .textSelection(.enabled)
          .lineLimit(8)
          .fixedSize(horizontal: false, vertical: true)
          .frame(maxWidth: .infinity, alignment: .leading)
          .padding(.horizontal, 12).padding(.vertical, 9)
      }
      if let plan = step.plan {
        ChatMarkdown(text: plan, size: .compact).padding(12)
      }
      if !step.todos.isEmpty {
        VStack(alignment: .leading, spacing: 6) {
          ForEach(Array(step.todos.enumerated()), id: \.offset) { _, todo in
            HStack(alignment: .firstTextBaseline, spacing: 8) {
              Image(
                systemName: todo.done
                  ? "checkmark.circle.fill" : todo.active ? "circle.dotted" : "circle"
              )
              .foregroundStyle(todo.done ? AppTheme.added : Color.secondary)
              Text(todo.text).strikethrough(todo.done).foregroundStyle(
                todo.done ? .secondary : .primary)
            }
            .font(.system(size: 13))
          }
        }
        .padding(12)
      }
      if let result = step.result {
        if hasHeader { divider }
        ToolOutput(value: result.content["output"]).padding(12)
      } else if let text = output ?? step.output?.string, !text.isEmpty {
        if hasHeader { divider }
        outputText(text)
      } else if let outputError {
        if hasHeader { divider }
        Text(outputError).font(.system(size: 12)).foregroundStyle(.secondary).padding(12)
      } else if step.outputRef != nil, rpc != nil {
        if hasHeader { divider }
        ProgressView().controlSize(.small).padding(12)
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .background(AppTheme.codeBackground, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    .padding(.bottom, 4)
    .task(id: step.id + (step.outputRef ?? "")) { await load() }
  }
  /// The row already names the subject; commands and absolute paths repeat in full, unclipped.
  private var showsInvocation: Bool {
    let invocation = step.invocation
    guard !invocation.isEmpty, step.tool.category != .plan else { return false }
    return step.tool.category == .command || invocation.hasPrefix("/")
      || invocation != step.tool.detail
  }
  /// Something sits above the output, so a rule separates them.
  private var hasHeader: Bool {
    showsInvocation || step.plan != nil || !step.todos.isEmpty
  }
  private var divider: some View { Rectangle().fill(AppTheme.hairline).frame(height: 1) }
  private func outputText(_ text: String) -> some View {
    let lines = text.split(separator: "\n", omittingEmptySubsequences: false)
    let clipped = !showsAllOutput && lines.count > outputLines
    let shown = clipped ? lines.prefix(outputLines).joined(separator: "\n") : text
    return VStack(alignment: .leading, spacing: 6) {
      Text(shown)
        .font(.system(size: 12, design: .monospaced))
        .foregroundStyle(step.failed ? AppTheme.removed : Color.secondary)
        .lineSpacing(1.5)
        .textSelection(.enabled)
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
      if clipped || (outputTotal.map { $0 > text.utf8.count } ?? false) {
        Button {
          change { showsAllOutput = true }
        } label: {
          Text(
            clipped
              ? "Show all \(lines.count) lines"
              : "Showing the first \(ByteCountFormatter.string(fromByteCount: Int64(text.utf8.count), countStyle: .file))"
          )
          .font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
        }
        .buttonStyle(.plain).disabled(!clipped)
      }
    }
    .padding(.horizontal, 12).padding(.vertical, 10)
  }
  private func load() async {
    guard let rpc, step.result == nil, output == nil, let reference = step.outputRef else {
      return
    }
    do {
      let page = try await Attachments.toolOutput(reference, rpc: rpc)
      change {
        output = page.text
        outputTotal = page.total
      }
    } catch {
      change { outputError = "Couldn’t load the output: \(error.localizedDescription)" }
    }
  }
  private func change(_ update: () -> Void) {
    if let resize { resize(update) } else { update() }
  }
}
