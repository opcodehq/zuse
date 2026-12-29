#if os(iOS)
  import ActivityKit
  import SwiftUI
  import ZuseWidgetLook

  /// The Live Activity for all running chats. The server starts it by this type's name.
  public struct ProgressAttributes: ActivityAttributes {
    public typealias ContentState = ProgressPicture
    public init() {}
  }

  extension ProgressState {
    public var symbol: String {
      switch self {
      case .waiting: "questionmark.circle.fill"
      case .failed: "xmark.circle.fill"
      case .working: "circle.dotted"
      case .done: "checkmark.circle.fill"
      }
    }
    public var color: Color {
      switch self {
      case .waiting: Look.orange
      case .failed: Look.red
      case .working, .done: Look.citron
      }
    }
    /// What a person has to know, in a word or two.
    fileprivate var word: String {
      switch self {
      case .waiting: "Needs you"
      case .failed: "Failed"
      case .working: "Working"
      case .done: "Finished"
      }
    }
  }

  extension ProgressChat {
    /// How far it is: what is done is solid, the step it is at is dotted. Nil while it works
    /// without a plan.
    fileprivate func fill(_ asOf: Date?) -> Fill? {
      guard let run, run.steps > 0, state != .done else {
        return state == .working ? nil : Fill(1, state.color)
      }
      let step = 1 / Double(run.steps)
      // Nobody knows whether it is still at that step.
      return Fill(Double(run.done) * step, next: asOf == nil ? step : 0, state.color)
    }
    fileprivate var start: Date { run?.start ?? began }
  }

  /// The logo of the agent at work.
  public struct AgentMark: View {
    let agent: String?
    let size: CGFloat

    public init(_ chat: ProgressChat, size: CGFloat = 18) {
      agent = chat.run?.agent
      self.size = size
    }
    private var image: String {
      switch agent {
      case "claude-code", "cliproxyapi": "provider-claude"
      case let agent? where Self.logos.contains(agent): "provider-\(agent)"
      default: "brand-mark"
      }
    }
    private static let logos: Set<String> = [
      "antigravity", "codex", "cursor", "devin", "gemini", "grok", "hermes", "kiro", "muse", "omp",
      "opencode", "pi", "zuse",
    ]
    public var body: some View {
      Image(image).renderingMode(.template).resizable().scaledToFit()
        .frame(width: size, height: size).accessibilityHidden(true)
    }
  }

  /// How long a run has been going or took, or since when that isn't known anymore.
  private struct ProgressClock: View {
    let chat: ProgressChat
    /// Set when the news is too old for a running clock.
    let asOf: Date?
    var side: HorizontalAlignment = .trailing

    var body: some View {
      Group {
        if let asOf {
          Text("at \(asOf, style: .time)")
        } else if !chat.state.live {
          Text(Duration.seconds(max(0, chat.began.timeIntervalSince(chat.start))), format: .time(pattern: .minuteSecond))
        } else {
          // A clock asks for all the width there is; this gives it that of its digits.
          Text(Date.now.timeIntervalSince(chat.start) < 3600 ? "00:00" : "0:00:00").hidden()
            .overlay(alignment: side == .leading ? .leading : .trailing) {
              Text(chat.start, style: .timer)
                .multilineTextAlignment(side == .leading ? .leading : .trailing)
            }
        }
      }
      .monospacedDigit().lineLimit(1).fixedSize()
    }
  }

  /// "4 of 7" with a large 4.
  private struct BigCount: View {
    let run: ProgressRun
    let size: CGFloat
    var body: some View {
      HStack(alignment: .firstTextBaseline, spacing: 5) {
        Text("\(run.done)").font(.system(size: size, weight: .semibold)).tracking(-size * 0.05)
        Text("of \(run.steps)").font(.system(size: max(15, size * 0.24), weight: .semibold))
      }
      .monospacedDigit().fixedSize()
      // As tall as the digits, without the room letters take above and below them.
      .padding(.vertical, -size * 0.24)
      .keepsClear()
    }
  }

  /// Lines added and removed.
  private struct Lines: View {
    let run: ProgressRun
    var body: some View {
      if run.added + run.removed > 0 {
        HStack(spacing: 7) {
          Text("+\(run.added)").foregroundStyle(Look.green)
          Text("−\(run.removed)").foregroundStyle(Look.red)
        }
        .monospacedDigit().lineLimit(1).fixedSize()
        .accessibilityElement()
        .accessibilityLabel("\(run.added) lines added, \(run.removed) removed")
      }
    }
  }

  /// A chat on one line that fills up as it gets on.
  private struct ProgressLane: View {
    let chat: ProgressChat
    let words: ProgressWords
    let asOf: Date?

    var body: some View {
      Link(destination: chat.link) {
        FillingTile(chat.fill(asOf)) {
          HStack(spacing: 9) {
            if chat.fill(asOf) == nil {
              AgentMark(chat).foregroundStyle(Look.citron)
            } else {
              AgentMark(chat)
            }
            Text(words.title).font(.system(size: 16, weight: .semibold)).lineLimit(1)
              .privacySensitive().keepsClear()
            Spacer(minLength: 8)
            Group {
              if chat.state != .working {
                Text(chat.state.word)
              } else if let count = words.count, asOf == nil {
                Text(count)
              } else {
                ProgressClock(chat: chat, asOf: asOf)
              }
            }
            .font(.system(size: 14, weight: .semibold)).monospacedDigit().lineLimit(1).fixedSize()
            .keepsClear()
          }
          .padding(.horizontal, 14)
          .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
      }
      .buttonStyle(.plain)
      .accessibilityElement(children: .ignore).accessibilityLabel(words.spoken)
      .accessibilityAddTraits(.isLink)
    }
  }

  /// Whose chat it is, over what it does.
  private struct ProgressHeading: View {
    let chat: ProgressChat
    let words: ProgressWords
    var body: some View {
      HStack(spacing: 9) {
        AgentMark(chat)
        Text(words.title).font(.system(size: 16, weight: .semibold)).lineLimit(1).privacySensitive()
        Spacer(minLength: 0)
      }
      .foregroundStyle(Look.text)
    }
  }

  /// One chat with all the room: how far it is, what it is at and the lines it changed.
  private struct ProgressAlone: View {
    let chat: ProgressChat
    let words: ProgressWords
    let asOf: Date?

    var body: some View {
      Link(destination: chat.link) {
        if chat.state == .done { finished } else { going }
      }
      .buttonStyle(.plain)
      .accessibilityElement(children: .ignore).accessibilityLabel(words.spoken)
      .accessibilityAddTraits(.isLink)
    }
    private var going: some View {
      VStack(spacing: 9) {
        HStack(spacing: 8) {
          ProgressHeading(chat: chat, words: words)
          ProgressClock(chat: chat, asOf: asOf)
            .font(.system(size: 13, weight: .medium)).foregroundStyle(Look.quiet)
        }
        .padding(.horizontal, 6)
        if let run = chat.run, run.steps > 0 {
          FillingTile(chat.fill(asOf), radius: 14) {
            BigCount(run: run, size: 40).padding(.horizontal, 12)
              .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
          }
          .frame(minHeight: 46)
        } else {
          FillingBar(chat.fill(asOf) ?? (asOf == nil ? .endless(Look.citron) : Fill(0, Look.citron)), height: 18)
            .frame(maxHeight: .infinity)
        }
        HStack(spacing: 8) {
          Text(words.line).lineLimit(1).privacySensitive()
            .foregroundStyle(chat.state == .working ? Look.quiet : chat.state.color)
          Spacer(minLength: 0)
          if let run = chat.run { Lines(run: run) }
        }
        .font(.system(size: 13, weight: .medium)).padding(.horizontal, 6)
      }
      .padding(.vertical, 4)
    }
    private var finished: some View {
      FillingTile(chat.fill(nil), radius: 16) {
        VStack(alignment: .leading, spacing: 3) {
          Spacer(minLength: 0)
          HStack(spacing: 8) {
            Image(systemName: "checkmark").font(.system(size: 15, weight: .bold))
            Text(words.title).font(.system(size: 18, weight: .semibold)).lineLimit(1).privacySensitive()
          }
          HStack(spacing: 4) {
            Text(words.count == nil ? "Finished in" : "All \(chat.run?.steps ?? 0) steps in")
            ProgressClock(chat: chat, asOf: nil)
          }
          .font(.system(size: 14, weight: .medium)).opacity(0.75)
          Spacer(minLength: 0)
        }
        .padding(.horizontal, 15).padding(.vertical, 11)
        .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
  }

  /// The running chats: on the lock screen, in the Dynamic Island, in the medium widget and in
  /// Settings.
  public struct ProgressCard: View {
    let picture: ProgressPicture
    let asOf: Date?
    let key: ProgressKey?

    public init(_ picture: ProgressPicture, asOf: Date?, key: ProgressKey?) {
      self.picture = picture
      self.asOf = asOf
      self.key = key
    }
    public var body: some View {
      if picture.chats.count == 1, picture.more == 0, let chat = picture.chats.first {
        ProgressAlone(chat: chat, words: ProgressWords(chat, key), asOf: asOf)
      } else {
        ProgressLanes(chats: picture.chats, more: picture.more, asOf: asOf, key: key)
      }
    }
  }

  private struct ProgressLanes: View {
    let chats: [ProgressChat]
    let more: Int
    let asOf: Date?
    let key: ProgressKey?
    var body: some View {
      VStack(spacing: 6) {
        ForEach(chats) { chat in
          HStack(spacing: 6) {
            ProgressLane(chat: chat, words: ProgressWords(chat, key), asOf: asOf)
            if more > 0, chat == chats.last {
              FillingTile(nil) {
                Text("+\(more)").font(.system(size: 14, weight: .semibold)).monospacedDigit()
                  .padding(.horizontal, 12).frame(maxHeight: .infinity)
              }
              .fixedSize(horizontal: true, vertical: false)
              .accessibilityElement().accessibilityLabel("\(more) more running")
            }
          }
          .frame(minHeight: 32, maxHeight: 58)
        }
      }
    }
  }

  /// The chat that matters most, filling a small widget from its foot.
  public struct ProgressTile: View {
    let chat: ProgressChat
    let words: ProgressWords
    let asOf: Date?

    public init(_ chat: ProgressChat, asOf: Date?, key: ProgressKey?) {
      self.chat = chat
      words = ProgressWords(chat, key)
      self.asOf = asOf
    }
    public var body: some View {
      FillingTile(chat.fill(asOf), axis: .vertical, radius: 0) {
        VStack(alignment: .leading, spacing: 0) {
          Text(words.title).font(.system(size: 14, weight: .semibold)).lineLimit(2)
            .privacySensitive().keepsClear()
          Spacer(minLength: 4)
          if let run = chat.run, run.steps > 0 {
            BigCount(run: run, size: 60)
          } else if chat.state == .working {
            FillingBar(asOf == nil ? .endless(Look.citron) : Fill(0, Look.citron), height: 18)
            Spacer(minLength: 4)
            ProgressClock(chat: chat, asOf: asOf, side: .leading)
              .font(.system(size: 32, weight: .semibold))
              .minimumScaleFactor(0.6)
          }
          Text(words.line).font(.system(size: 13, weight: .semibold)).lineLimit(1)
            .privacySensitive().padding(.top, 11).keepsClear()
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
      }
      .accessibilityElement(children: .ignore).accessibilityLabel(words.spoken)
    }
  }

  /// A large widget: the chat that matters most in full, over the others or its steps.
  public struct ProgressBoard: View {
    let picture: ProgressPicture
    let asOf: Date?
    let key: ProgressKey?

    public init(_ picture: ProgressPicture, asOf: Date?, key: ProgressKey?) {
      self.picture = picture
      self.asOf = asOf
      self.key = key
    }
    public var body: some View {
      if let chat = picture.chats.first {
        let words = ProgressWords(chat, key)
        let others = Array(picture.chats.dropFirst())
        let listed = others.count > 1 ? 0 : min(words.steps.count, others.isEmpty ? 5 : 3)
        VStack(spacing: 6) {
          Link(destination: chat.link) {
            VStack(spacing: 6) {
              ProgressHeading(chat: chat, words: words)
                .padding(.horizontal, 11).padding(.top, 8).padding(.bottom, 4)
              hero(chat, words).frame(minHeight: 84, maxHeight: listed == 0 ? 150 : 104)
              if let run = chat.run { facts(chat, run) }
            }
          }
          .buttonStyle(.plain)
          .accessibilityElement(children: .ignore).accessibilityLabel(words.spoken)
          if !others.isEmpty {
            ProgressLanes(chats: others, more: picture.more, asOf: asOf, key: key)
          }
          if listed > 0 { steps(words, most: listed) }
        }
        .frame(maxHeight: .infinity, alignment: .top)
      }
    }

    private func hero(_ chat: ProgressChat, _ words: ProgressWords) -> some View {
      FillingTile(chat.fill(asOf), radius: 18) {
        VStack(alignment: .leading, spacing: 0) {
          if chat.fill(asOf) == nil {
            FillingBar(asOf == nil ? .endless(Look.citron) : Fill(0, Look.citron), height: 18)
          }
          Spacer(minLength: 0)
          if let run = chat.run, run.steps > 0 {
            BigCount(run: run, size: 72)
          } else {
            Text(words.line).font(.system(size: 24, weight: .semibold)).lineLimit(1)
              .minimumScaleFactor(0.7)
          }
        }
        .padding(15)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
      }
    }
    private func facts(_ chat: ProgressChat, _ run: ProgressRun) -> some View {
      HStack(spacing: 6) {
        fact("Time") { ProgressClock(chat: chat, asOf: asOf, side: .leading) }
        fact("Lines") {
          HStack(spacing: 5) {
            Text("+\(run.added)").foregroundStyle(run.added > 0 ? Look.green : Look.text)
            if run.removed > 0 { Text("−\(run.removed)").foregroundStyle(Look.red) }
          }
        }
        fact("Files") { Text("\(run.files)") }
      }
    }
    private func fact(_ name: String, @ViewBuilder _ value: () -> some View) -> some View {
      FillingTile(nil, radius: 14) {
        VStack(alignment: .leading, spacing: 1) {
          Text(name).font(.system(size: 12, weight: .medium)).foregroundStyle(Look.quiet)
          value().font(.system(size: 17, weight: .semibold)).monospacedDigit()
            .lineLimit(1).minimumScaleFactor(0.6)
        }
        .padding(.horizontal, 12).padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
      }
    }
    /// The one it is at, with what came before and what comes next.
    @ViewBuilder private func steps(_ words: ProgressWords, most: Int) -> some View {
      let done = words.steps.count { $0.place == .done }
      let from = max(0, min(done - most / 2, words.steps.count - most))
      VStack(alignment: .leading, spacing: 0) {
        ForEach(Array(words.steps.dropFirst(from).prefix(most).enumerated()), id: \.offset) { _, step in
          HStack(spacing: 10) {
            StepMark(
              step.place == .done ? .done : step.place == .now ? .now : .ahead)
            Text(step.name).lineLimit(1).privacySensitive()
              .fontWeight(step.place == .now ? .semibold : .regular)
              .foregroundStyle(step.place == .now ? Look.text : Look.quiet)
          }
          .font(.system(size: 14))
          .frame(maxWidth: .infinity, minHeight: 18, maxHeight: 32, alignment: .leading)
          .accessibilityElement(children: .ignore)
          .accessibilityLabel(
            step.place == .done ? "\(step.name), done" : step.place == .now ? "\(step.name), now" : step.name)
        }
      }
      .padding(.horizontal, 12)
    }
  }

  /// Beside the camera: how far the chat that matters most is.
  public struct ProgressGlance: View {
    let chat: ProgressChat
    let asOf: Date?
    public init(_ chat: ProgressChat, asOf: Date?) {
      self.chat = chat
      self.asOf = asOf
    }
    public var body: some View {
      Group {
        if chat.state != .working {
          Image(systemName: chat.state.symbol)
        } else if let run = chat.run, run.steps > 0 {
          Text("\(run.done)/\(run.steps)").monospacedDigit()
        } else {
          ProgressClock(chat: chat, asOf: asOf)
        }
      }
      .font(.system(size: 14, weight: .semibold)).foregroundStyle(chat.state.color)
    }
  }
#endif
