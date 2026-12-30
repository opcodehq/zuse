import ActivityKit
import SwiftUI
import WidgetKit
import ZuseProgress
import ZuseWidgetLook

/// Running chats on the lock screen and in the Dynamic Island.
struct ProgressActivity: Widget {
  var body: some WidgetConfiguration {
    ActivityConfiguration(for: ProgressAttributes.self) { context in
      let picture = context.state
      ProgressCard(picture, asOf: context.asOf, key: .saved())
        .padding(9)
        // One chat has a tile between two lines; more are a lane each. iOS cuts off after 160.
        .frame(height: height(picture))
        .activityBackgroundTint(Look.card)
        .widgetURL(picture.chats.first?.link)
    } dynamicIsland: { context in
      let picture = context.state
      let first = picture.chats.first
      return DynamicIsland {
        DynamicIslandExpandedRegion(.bottom) {
          // The camera takes the height of a third lane.
          let shown = picture.first(2)
          ProgressCard(shown, asOf: context.asOf, key: .saved())
            .frame(height: height(shown) - 26)
        }
      } compactLeading: {
        if let first {
          AgentMark(first, size: 17).foregroundStyle(first.state.color)
            .accessibilityElement().accessibilityLabel(picture.summary)
        }
      } compactTrailing: {
        if let first { ProgressGlance(first, asOf: context.asOf) }
      } minimal: {
        if let first {
          AgentMark(first, size: 16).foregroundStyle(first.state.color)
            .accessibilityElement().accessibilityLabel(picture.summary)
        }
      }
      .widgetURL(first?.link)
    }
  }
  private func height(_ picture: ProgressPicture) -> CGFloat {
    switch picture.chats.count {
    case 0: 0
    case 1: picture.live ? 142 : 92
    case let lanes: CGFloat(lanes) * 45 + 18
    }
  }
}

extension ActivityViewContext<ProgressAttributes> {
  /// Set once the server hasn't said for a while that this still holds.
  var asOf: Date? { isStale ? .now.addingTimeInterval(-ProgressUpdate.stale) : nil }
}
