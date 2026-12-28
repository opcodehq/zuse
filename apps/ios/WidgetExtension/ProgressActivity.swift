import ActivityKit
import SwiftUI
import WidgetKit
import ZuseProgress

/// Running chats on the lock screen and in the Dynamic Island.
struct ProgressActivity: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: ProgressAttributes.self) { context in
      let picture = context.state
      ProgressCard(picture, asOf: context.asOf, key: .saved())
        .padding(16)
        .activityBackgroundTint(nil)
        .widgetURL(picture.chats.first?.link)
    } dynamicIsland: { context in
      let picture = context.state
      let first = picture.chats.first
      let key = ProgressKey.saved()
      return DynamicIsland {
        DynamicIslandExpandedRegion(.leading) {
          Image("brand-mark").resizable().scaledToFit().frame(width: 22, height: 22)
            .padding(.leading, 4).accessibilityLabel("Zuse")
        }
        DynamicIslandExpandedRegion(.trailing) {
          if picture.more > 0 {
            Text("+\(picture.more) more").font(.footnote).foregroundStyle(.secondary)
          }
        }
        DynamicIslandExpandedRegion(.center) {
          Text(picture.summary).font(.footnote.weight(.semibold)).lineLimit(1)
        }
        DynamicIslandExpandedRegion(.bottom) {
          VStack(spacing: 8) {
            ForEach(picture.chats) { chat in
              Link(destination: chat.link) { ProgressRow(chat, asOf: context.asOf, key: key) }
            }
          }
          .padding(.horizontal, 4)
        }
      } compactLeading: {
        if let first {
          Image(systemName: first.state.symbol).foregroundStyle(first.state.tint)
            .accessibilityLabel(picture.summary)
        }
      } compactTrailing: {
        if picture.working + picture.waiting > 1 {
          Text("\(picture.working + picture.waiting)").monospacedDigit()
            .accessibilityHidden(true)
        } else if let first {
          ProgressDetail(first, asOf: context.asOf).font(.footnote)
        }
      } minimal: {
        if let first {
          Image(systemName: first.state.symbol).foregroundStyle(first.state.tint)
            .accessibilityLabel(picture.summary)
        }
      }
      .widgetURL(first?.link)
    }
  }
}

extension ActivityViewContext<ProgressAttributes> {
  /// Set once the server hasn't said for a while that this still holds.
  var asOf: Date? { isStale ? .now.addingTimeInterval(-ProgressUpdate.stale) : nil }
}
