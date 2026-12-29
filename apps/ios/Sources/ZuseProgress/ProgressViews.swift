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

  /// How long a chat has been running, or the word for its state.
  public struct ProgressDetail: View {
    let chat: ProgressChat
    /// Set when the news is too old for a running clock.
    let asOf: Date?

    public init(_ chat: ProgressChat, asOf: Date?) {
      self.chat = chat
      self.asOf = asOf
    }
    public var body: some View {
      Group {
        if chat.state == .working {
          if let asOf {
            Text("at \(asOf, style: .time)")
          } else {
            // A clock asks for all the width there is; this gives it that of its digits.
            Text("0:00:00").hidden().overlay(alignment: .trailing) {
              Text(chat.began, style: .timer).multilineTextAlignment(.trailing)
            }
          }
        } else {
          Text(chat.state == .waiting ? "Needs you" : chat.state == .failed ? "Failed" : "Finished")
            .foregroundStyle(chat.state == .waiting ? AnyShapeStyle(.orange) : AnyShapeStyle(.secondary))
        }
      }
      .monospacedDigit().lineLimit(1).fixedSize()
      .accessibilityLabel(chat.state.text)
    }
  }

  /// One chat: its state, its title and how long it has been running.
  public struct ProgressRow: View {
    let chat: ProgressChat
    let asOf: Date?
    let key: ProgressKey?

    public init(_ chat: ProgressChat, asOf: Date?, key: ProgressKey?) {
      self.chat = chat
      self.asOf = asOf
      self.key = key
    }
    public var body: some View {
      HStack(spacing: 8) {
        ProgressMark(chat.state).frame(width: 18).accessibilityHidden(true)
        Text(chat.name(key)).lineLimit(1).privacySensitive()
        Spacer(minLength: 8)
        ProgressDetail(chat, asOf: asOf).foregroundStyle(.secondary)
      }
      .font(.subheadline)
      .accessibilityElement(children: .combine)
    }
  }

  extension ProgressChat {
    /// Its title, when the phone has it and may show it.
    public func name(_ key: ProgressKey?) -> String { title ?? key?.title(of: self) ?? "Chat" }
  }

  /// The chats with a line that sums them up: on the lock screen, in the Dynamic Island, in the
  /// medium widget and in Settings.
  public struct ProgressCard: View {
    let picture: ProgressPicture
    let asOf: Date?
    let key: ProgressKey?
    /// The Dynamic Island has less room than the lock screen.
    let spacing: CGFloat

    public init(_ picture: ProgressPicture, asOf: Date?, key: ProgressKey?, spacing: CGFloat = 11) {
      self.picture = picture
      self.asOf = asOf
      self.key = key
      self.spacing = spacing
    }
    public var body: some View {
      VStack(alignment: .leading, spacing: spacing) {
        HStack(spacing: 8) {
          Image("brand-mark").resizable().scaledToFit().frame(width: 18, height: 18)
            .accessibilityLabel("Zuse")
          Text(picture.summary).font(.subheadline.weight(.semibold))
          Spacer(minLength: 0)
          if picture.more > 0 {
            Text("+\(picture.more) more").font(.footnote).foregroundStyle(.secondary)
          }
        }
        ForEach(picture.chats) { chat in
          Link(destination: chat.link) { ProgressRow(chat, asOf: asOf, key: key) }
            .buttonStyle(.plain)
        }
      }
    }
  }
#endif
