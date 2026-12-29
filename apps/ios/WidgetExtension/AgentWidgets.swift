import AppIntents
import SwiftUI
import WidgetKit
import ZuseAgentWidgets
import ZuseProgress

/// A widget an agent made, on the Home Screen. The person picks which one.
struct AgentWidgets: Widget {
  var body: some WidgetConfiguration {
    AppIntentConfiguration(
      kind: "agent", intent: ChooseAgentWidget.self, provider: AgentWidgetProvider()
    ) { entry in
      AgentWidgetEntryView(entry: entry).containerBackground(.background, for: .widget)
    }
    .configurationDisplayName("Made by your agents")
    .description("Ask an agent for a widget, then pick it here.")
    .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
  }
}

struct ChooseAgentWidget: WidgetConfigurationIntent {
  static let title: LocalizedStringResource = "Choose a widget"
  @Parameter(title: "Widget") var widget: AgentWidgetChoice?
}

struct AgentWidgetChoice: AppEntity {
  static let typeDisplayRepresentation: TypeDisplayRepresentation = "Widget"
  static let defaultQuery = AgentWidgetChoices()
  let id: String
  let title: String
  var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(title)") }

  init(_ widget: AgentWidget) {
    id = widget.id
    title = widget.title
  }
}

struct AgentWidgetChoices: EntityQuery {
  func entities(for ids: [String]) -> [AgentWidgetChoice] {
    ids.compactMap { AgentWidgetStore.shared?.widget($0) }.map(AgentWidgetChoice.init)
  }
  func suggestedEntities() -> [AgentWidgetChoice] {
    (AgentWidgetStore.shared?.all() ?? []).map(AgentWidgetChoice.init)
  }
  func defaultResult() -> AgentWidgetChoice? {
    AgentWidgetStore.shared?.chosen().map(AgentWidgetChoice.init)
  }
}

struct AgentWidgetEntry: TimelineEntry {
  let date: Date
  let widget: AgentWidget?
}

struct AgentWidgetProvider: AppIntentTimelineProvider {
  func placeholder(in context: Context) -> AgentWidgetEntry {
    AgentWidgetEntry(date: .now, widget: .sample)
  }
  func snapshot(for choice: ChooseAgentWidget, in context: Context) -> AgentWidgetEntry {
    let entry = entry(for: choice.widget)
    return entry.widget == nil && context.isPreview ? placeholder(in: context) : entry
  }
  func timeline(for choice: ChooseAgentWidget, in context: Context) -> Timeline<AgentWidgetEntry> {
    // The app reloads this when the widget changes. Tomorrow a time of day isn't enough anymore.
    let now = entry(for: choice.widget)
    let midnight = Calendar.current.startOfDay(for: now.date.addingTimeInterval(24 * 60 * 60))
    return Timeline(
      entries: [now, AgentWidgetEntry(date: midnight, widget: now.widget)], policy: .never)
  }
  private func entry(for choice: AgentWidgetChoice?) -> AgentWidgetEntry {
    AgentWidgetEntry(date: .now, widget: choice.flatMap { AgentWidgetStore.shared?.widget($0.id) })
  }
}

struct AgentWidgetEntryView: View {
  let entry: AgentWidgetEntry
  @Environment(\.widgetFamily) private var family

  var body: some View {
    if let widget = entry.widget {
      let small = family == .systemSmall
      let chat = ChatLink.url(chat: widget.chatID)
      // Spread out when everything still fits.
      ViewThatFits(in: .vertical) {
        ForEach([14, 8], id: \.self) { (spacing: CGFloat) in
          AgentWidgetView(
            widget, saved: small ? nil : saved(widget), spacing: spacing, buttons: !small
          ) { link in
            link.map { AgentWidgetLink.url($0, on: widget) } ?? chat
          }
        }
      }
      .frame(maxHeight: .infinity, alignment: .top)
      .privacySensitive()
      .widgetURL(chat)
    } else {
      VStack(spacing: 8) {
        Image("brand-mark").resizable().scaledToFit().frame(width: 24, height: 24)
          .accessibilityHidden(true)
        Text("Touch and hold to choose a widget your agents made.")
          .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
      }
    }
  }
  private func saved(_ widget: AgentWidget) -> Text {
    Calendar.current.isDate(widget.updated, inSameDayAs: entry.date)
      ? Text(widget.updated, style: .time)
      : Text(widget.updated, format: .dateTime.month(.abbreviated).day())
  }
}
