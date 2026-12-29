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
      return DynamicIsland {
        DynamicIslandExpandedRegion(.bottom) {
          ProgressCard(picture, asOf: context.asOf, key: .saved(), rowHeight: 27)
            .padding(.horizontal, 4)
        }
      } compactLeading: {
        if let first {
          ProgressMark(first.state, size: 16)
            .accessibilityElement().accessibilityLabel(picture.summary)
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
          ProgressMark(first.state, size: 16)
            .accessibilityElement().accessibilityLabel(picture.summary)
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
