import SwiftUI
import WidgetKit
import ZuseProgress

/// Running chats on the Home Screen and the lock screen.
struct ProgressWidget: Widget {
  var body: some WidgetConfiguration {
    StaticConfiguration(kind: "progress", provider: ProgressProvider()) { entry in
      ProgressWidgetView(shown: entry.shown)
        .containerBackground(.background, for: .widget)
    }
    .configurationDisplayName("Running chats")
    .description("What your agents are doing, and which need you.")
    .supportedFamilies([
      .systemSmall, .systemMedium, .accessoryRectangular, .accessoryCircular, .accessoryInline,
    ])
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
    let count = picture.waiting > 0 ? picture.waiting : picture.working
    Group {
      switch family {
      case .accessoryInline: Label(picture.summary, systemImage: symbol(picture))
      case .accessoryCircular:
        ZStack {
          AccessoryWidgetBackground()
          VStack(spacing: 0) {
            Image(systemName: symbol(picture)).font(.system(size: 14, weight: .semibold))
            if picture.live { Text("\(count)").font(.title3.weight(.semibold)).monospacedDigit() }
          }
        }
        .accessibilityElement().accessibilityLabel(picture.summary)
      case .accessoryRectangular:
        VStack(alignment: .leading, spacing: 1) {
          Label(picture.summary, systemImage: symbol(picture)).font(.headline).lineLimit(1)
          ForEach(picture.chats.prefix(2)) { chat in
            HStack(spacing: 6) {
              Text(chat.name(key)).lineLimit(1).privacySensitive()
              Spacer(minLength: 0)
              ProgressDetail(chat, asOf: asOf).foregroundStyle(.secondary)
            }
            .font(.footnote)
          }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
      case .systemSmall:
        if let first = picture.chats.first {
          VStack(alignment: .leading, spacing: 4) {
            HStack {
              Image(systemName: first.state.symbol).font(.title3).foregroundStyle(first.state.tint)
                .accessibilityHidden(true)
              Spacer()
              Image("brand-mark").resizable().scaledToFit().frame(width: 18, height: 18)
                .accessibilityHidden(true)
            }
            Spacer(minLength: 4)
            Text(first.name(key)).font(.subheadline.weight(.semibold)).lineLimit(2)
              .privacySensitive()
            ProgressDetail(first, asOf: asOf).font(.footnote).foregroundStyle(.secondary)
            if picture.working + picture.waiting > 1 {
              Text(picture.summary).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                .minimumScaleFactor(0.8)
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
        }
      default:
        ProgressCard(picture, asOf: asOf, key: key)
          .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      }
    }
    .widgetURL(picture.chats.first?.link)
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
        Text(text).font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center)
      }
    }
  }

  private func symbol(_ picture: ProgressPicture) -> String {
    (picture.chats.first?.state ?? .working).symbol
  }
}
