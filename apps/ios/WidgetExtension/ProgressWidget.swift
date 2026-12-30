import SwiftUI
import WidgetKit
import ZuseProgress
import ZuseWidgetLook

/// Running chats on the Home Screen and the lock screen.
struct ProgressWidget: Widget {
  var body: some WidgetConfiguration {
    StaticConfiguration(kind: "progress", provider: ProgressProvider()) { entry in
      ProgressWidgetView(shown: entry.shown)
        .followsTint()
        .containerBackground(Look.card, for: .widget)
    }
    .configurationDisplayName("Running chats")
    .description("What your agents are doing, and which need you.")
    .supportedFamilies([
      .systemSmall, .systemMedium, .systemLarge, .accessoryRectangular, .accessoryCircular,
      .accessoryInline,
    ])
    // A small one fills up to its edges.
    .contentMarginsDisabled()
  }
}

struct ProgressEntry: TimelineEntry {
  let date: Date
  let shown: ProgressUpdate.Shown
}

struct ProgressProvider: TimelineProvider {
  func placeholder(in context: Context) -> ProgressEntry { .sample }
  func getSnapshot(in context: Context, completion: @escaping (ProgressEntry) -> Void) {
    completion(context.isPreview ? .sample : entries()[0])
  }
  func getTimeline(
    in context: Context, completion: @escaping (Timeline<ProgressEntry>) -> Void
  ) {
    // The app reloads this when it hears of a change; until then it only ages.
    completion(Timeline(entries: entries(), policy: .never))
  }
  private func entries(now: Date = .now) -> [ProgressEntry] {
    guard let update = ProgressStore.shared?.load() else {
      return [ProgressEntry(date: now, shown: .nothing)]
    }
    return ([now] + update.changes.filter { $0 > now }).map {
      ProgressEntry(date: $0, shown: update.shown(at: $0))
    }
  }
}

extension ProgressEntry {
  fileprivate static var sample: ProgressEntry {
    ProgressEntry(date: .now, shown: .chats(.sample(at: .now), asOf: nil))
  }
}

struct ProgressWidgetView: View {
  let shown: ProgressUpdate.Shown
  @Environment(\.widgetFamily) private var family

  var body: some View {
    switch shown {
    case .chats(let picture, let asOf): chats(picture, asOf)
    case .nothing: message("Nothing running", "checkmark.circle")
    case .outdated: message("Open Zuse for the latest", "arrow.clockwise.circle")
    }
  }

  @ViewBuilder private func chats(_ picture: ProgressPicture, _ asOf: Date?) -> some View {
    let key = ProgressKey.saved()
    Group {
      switch family {
      case .accessoryInline: Label(picture.summary, systemImage: symbol(picture))
      case .accessoryCircular: ring(picture)
      case .accessoryRectangular:
        if let first = picture.chats.first { glance(first, key, asOf) }
      case .systemSmall:
        if let first = picture.chats.first { ProgressTile(first, asOf: asOf, key: key) }
      case .systemLarge: ProgressBoard(picture, asOf: asOf, key: key).padding(9)
      default: ProgressCard(picture, asOf: asOf, key: key).padding(9)
      }
    }
    .widgetURL(picture.chats.first?.link)
  }

  /// How far the chat that matters most is, around how many run.
  private func ring(_ picture: ProgressPicture) -> some View {
    let run = picture.chats.first?.run
    let steps = max(run?.steps ?? 0, 1)
    return Gauge(value: Double(run?.done ?? 0), in: 0...Double(steps)) {
      EmptyView()
    } currentValueLabel: {
      if let run, run.steps > 0, picture.waiting == 0 {
        Text("\(run.done)/\(run.steps)").monospacedDigit()
      } else {
        Image(systemName: symbol(picture))
      }
    }
    .gaugeStyle(.accessoryCircularCapacity)
    .accessibilityElement().accessibilityLabel(picture.summary)
  }
  private func glance(_ chat: ProgressChat, _ key: ProgressKey?, _ asOf: Date?) -> some View {
    let words = ProgressWords(chat, key)
    return VStack(alignment: .leading, spacing: 3) {
      HStack(spacing: 5) {
        AgentMark(chat, size: 13)
        Text(words.title).lineLimit(1).privacySensitive()
        Spacer(minLength: 4)
        if let run = chat.run, run.steps > 0 { Text("\(run.done)/\(run.steps)").monospacedDigit() }
      }
      .font(.headline)
      if let run = chat.run, run.steps > 0 {
        ProgressView(value: Double(run.done), total: Double(run.steps)).widgetAccentable()
      }
      Text(words.line).font(.footnote).lineLimit(1).privacySensitive()
    }
    .frame(maxWidth: .infinity, alignment: .leading)
    .accessibilityElement(children: .ignore).accessibilityLabel(words.spoken)
  }

  @ViewBuilder private func message(_ text: String, _ symbol: String) -> some View {
    switch family {
    case .accessoryInline, .accessoryRectangular: Label(text, systemImage: symbol)
    case .accessoryCircular:
      ZStack {
        AccessoryWidgetBackground()
        Image(systemName: symbol).font(.title3)
      }
      .accessibilityElement().accessibilityLabel(text)
    default:
      VStack(spacing: 8) {
        Image("brand-mark").resizable().scaledToFit().frame(width: 24, height: 24)
          .accessibilityHidden(true)
        Text(text).font(.footnote).foregroundStyle(Look.quiet).multilineTextAlignment(.center)
      }
      .foregroundStyle(Look.text).padding(16)
    }
  }

  private func symbol(_ picture: ProgressPicture) -> String {
    (picture.chats.first?.state ?? .working).symbol
  }
}
