#if os(iOS)
  import ActivityKit
  import SwiftUI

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
    fileprivate var tint: Color {
      switch self {
      case .waiting: .orange
      case .failed: .red
      // The app's lime.
      case .working, .done: Color(red: 140 / 255, green: 201 / 255, blue: 33 / 255)
      }
    }
  }

  /// A chat's state in color: an open ring while it works, a symbol otherwise.
  public struct ProgressMark: View {
    let state: ProgressState
    let size: CGFloat

    public init(_ state: ProgressState, size: CGFloat = 14) {
      self.state = state
      self.size = size
    }
    public var body: some View {
      Group {
        if state == .working {
          Circle().stroke(Color.primary.opacity(0.15), lineWidth: size / 7)
            .overlay {
              Circle().trim(from: 0, to: 0.3).rotation(.degrees(-90))
                .stroke(state.tint, style: StrokeStyle(lineWidth: size / 7, lineCap: .round))
            }
            .padding(size / 14)
        } else {
          Image(systemName: state.symbol).resizable().scaledToFit().foregroundStyle(state.tint)
        }
      }
      .frame(width: size, height: size)
    }
  }

  extension ProgressState {
    /// What a person has to know, in a word or two.
    var word: String {
      switch self {
      case .waiting: "Needs you"
      case .failed: "Failed"
      case .working: "Working"
      case .done: "Finished"
      }
    }
  }

  /// How long a chat has been running, or since when that isn't known anymore.
  struct ProgressClock: View {
    let chat: ProgressChat
    /// Set when the news is too old for a running clock.
    let asOf: Date?

    var body: some View {
      Group {
        if let asOf {
          Text("at \(asOf, style: .time)")
        } else {
          // A clock asks for all the width there is; this gives it that of its digits.
          Text("0:00:00").hidden().overlay(alignment: .trailing) {
            Text(chat.began, style: .timer).multilineTextAlignment(.trailing)
          }
        }
      }
      .monospacedDigit().lineLimit(1).fixedSize()
    }
  }

  /// How long a chat has been running, or the word for its state.
  public struct ProgressDetail: View {
    let chat: ProgressChat
    let asOf: Date?

    public init(_ chat: ProgressChat, asOf: Date?) {
      self.chat = chat
      self.asOf = asOf
    }
    public var body: some View {
      Group {
        if chat.state == .working {
          ProgressClock(chat: chat, asOf: asOf)
        } else {
          Text(chat.state.word).lineLimit(1).fixedSize()
            .foregroundStyle(chat.state == .waiting ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
        }
      }
      .accessibilityLabel(chat.state.text)
    }
  }

  extension ProgressChat {
    /// Its title, when the phone has it and may show it.
    public func name(_ key: ProgressKey?) -> String { title ?? key?.title(of: self) ?? "Chat" }
  }

  /// The state of the chat that matters most, above its title.
  public struct ProgressStatus: View {
    let chat: ProgressChat

    public init(_ chat: ProgressChat) { self.chat = chat }
    public var body: some View {
      HStack(spacing: 6) {
        ProgressMark(chat.state, size: 13).accessibilityHidden(true)
        Text(chat.state.word)
          .foregroundStyle(chat.state == .waiting ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
      }
      .font(.footnote.weight(.semibold)).lineLimit(1)
    }
  }

  /// The chat that matters most, large, over the others: on the lock screen, in the Dynamic Island,
  /// in the medium widget and in Settings.
  public struct ProgressCard: View {
    let picture: ProgressPicture
    let asOf: Date?
    let key: ProgressKey?
    /// Of each of the other chats. The Dynamic Island has less room than the lock screen.
    let rowHeight: CGFloat

    public init(_ picture: ProgressPicture, asOf: Date?, key: ProgressKey?, rowHeight: CGFloat = 34) {
      self.picture = picture
      self.asOf = asOf
      self.key = key
      self.rowHeight = rowHeight
    }
    public var body: some View {
      VStack(alignment: .leading, spacing: 0) {
        if let first = picture.chats.first {
          Link(destination: first.link) { lead(first) }.buttonStyle(.plain)
          // The widget is taller than its text: the others sit at its foot.
          if picture.chats.count > 1 { Spacer(minLength: 8) }
        }
        ForEach(picture.chats.dropFirst()) { chat in
          Link(destination: chat.link) { row(chat) }.buttonStyle(.plain)
        }
      }
    }

    private func lead(_ chat: ProgressChat) -> some View {
      VStack(alignment: .leading, spacing: 3) {
        HStack(spacing: 8) {
          ProgressStatus(chat)
          Spacer(minLength: 0)
          if picture.more > 0 {
            Text("+\(picture.more) more").font(.footnote).foregroundStyle(.secondary)
          }
          if chat.state == .working {
            ProgressClock(chat: chat, asOf: asOf).font(.footnote).foregroundStyle(.secondary)
          }
          Image("brand-mark").resizable().scaledToFit().frame(width: 16, height: 16)
            .accessibilityLabel("Zuse")
        }
        // On its own it has the whole widget: its title sits at the foot, with room for a second line.
        let alone = picture.chats.count == 1
        if alone { Spacer(minLength: 0) }
        Text(chat.name(key)).font(.title3.weight(.semibold)).lineLimit(alone ? 2 : 1).privacySensitive()
      }
      .accessibilityElement(children: .combine)
    }

    private func row(_ chat: ProgressChat) -> some View {
      HStack(spacing: 8) {
        Text(chat.name(key)).lineLimit(1).privacySensitive()
        Spacer(minLength: 8)
        ProgressDetail(chat, asOf: asOf).font(.footnote).foregroundStyle(.secondary)
      }
      .font(.subheadline)
      .frame(height: rowHeight)
      .overlay(alignment: .top) { Color.primary.opacity(0.12).frame(height: 0.5) }
      .accessibilityElement(children: .combine)
    }
  }
#endif
