import SwiftUI
import ZuseCore

/// An Intern's picture: its own image when it has one, otherwise its mascot.
struct InternAvatarView: View {
  let intern: Intern
  var size: CGFloat = 28
  var body: some View {
    Group {
      if let image = Self.image(intern.config.avatarImage) {
        Image(nativeImage: image).resizable().scaledToFill()
          .frame(width: size, height: size)
          .clipShape(RoundedRectangle(cornerRadius: size * 0.2, style: .continuous))
      } else {
        InternMascotView(avatar: intern.avatar, resting: intern.status != .active, size: size)
      }
    }
    .frame(width: size, height: size)
    .accessibilityHidden(true)
  }
  private static func image(_ url: String?) -> NativeImage? {
    guard let url, let comma = url.firstIndex(of: ","), url.hasPrefix("data:image/"),
      let data = Data(base64Encoded: String(url[url.index(after: comma)...]))
    else { return nil }
    return NativeImage(data: data)
  }
}

/// Only visible conversation mascots request frames. Still art also covers older bridges.
struct LiveInternFace: View {
  let avatar: InternAvatar
  let act: InternMotion
  let size: CGFloat
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @Environment(\.scenePhase) private var phase
  @State private var frame: [InternMascotView.Outline] = []

  private struct Playback: Equatable {
    let avatar: InternAvatar
    let act: InternMotion
    let playing: Bool
  }

  var body: some View {
    let playing = !reduceMotion && phase == .active
    InternMascotView(avatar: avatar, size: size, outlines: playing ? frame : [])
      .accessibilityHidden(true)
      .task(id: Playback(avatar: avatar, act: act, playing: playing)) {
        frame = []
        guard playing, let bridge = try? NativePairing() else { return }
        let start = Date()
        let (face, color) = InternMascots.resolve(avatar)
        while !Task.isCancelled {
          let next = await Self.render(
            bridge, face.id, color.body, act.rawValue, Date().timeIntervalSince(start))
          guard !Task.isCancelled, !next.isEmpty else { return }
          frame = next
          try? await Task.sleep(for: .milliseconds(act == .idle ? 80 : 40))
        }
      }
  }

  nonisolated private static func render(
    _ bridge: NativePairing, _ mascot: String, _ color: UInt32, _ act: String, _ seconds: Double
  ) async -> [InternMascotView.Outline] {
    guard
      let result = try? bridge.request([
        "op": .string("mascotFrame"), "mascot": .string(mascot), "color": .number(Double(color)),
        "act": .string(act), "seconds": .number(max(0, seconds)),
      ])
    else { return [] }
    return result["layers"].array.compactMap { layer in
      guard let data = layer["path"].string, let rgb = layer["color"].int,
        case .number(let alpha) = layer["alpha"]
      else { return nil }
      return .init(
        path: InternMascotView.outline(data), color: UInt32(rgb),
        alpha: alpha, lit: layer["lit"].bool)
    }
  }
}

struct InternMascotView: View {
  let avatar: InternAvatar
  var resting = false
  var size: CGFloat = 28
  struct Outline: Sendable {
    let path: Path
    let color: UInt32
    let alpha: Double
    let lit: Bool
  }
  var outlines: [Outline] = []
  /// "flat" or "solid", from Appearance settings.
  @AppStorage("native.mascotStyle") private var style = "flat"
  var body: some View {
    let (mascot, color) = InternMascots.resolve(avatar)
    Canvas { context, canvas in
      context.translateBy(x: canvas.width / 2, y: canvas.height / 2)
      context.scaleBy(
        x: canvas.width / InternMascots.side, y: canvas.height / InternMascots.side)
      if !outlines.isEmpty {
        for layer in outlines {
          let tint = Color(hex: layer.color)
          context.opacity = layer.alpha
          context.fill(
            layer.path,
            with: layer.lit && style == "solid"
              ? Self.light(on: layer.path.boundingRect, color: tint) : .color(tint))
        }
        return
      }
      for layer in resting ? mascot.resting : mascot.awake {
        let path = Self.path(layer.path)
        if layer.color == nil && style == "solid" {
          context.fill(path, with: Self.light(on: path.boundingRect, color: Color(hex: color.body)))
        } else {
          let fill = Color(hex: layer.color ?? color.body).opacity(layer.alpha)
          context.fill(path, with: .color(fill))
        }
      }
    }
    .frame(width: size, height: size)
  }
  /// The 3D style's shading, as `Layer::shaded` in the Rust engine does it.
  private static func light(on box: CGRect, color: Color) -> GraphicsContext.Shading {
    let shadow = Color(hex: 0x12061f)
    return .radialGradient(
      Gradient(stops: [
        .init(color: color.mix(with: .white, by: 0.62, in: .device), location: 0),
        .init(color: color.mix(with: .white, by: 0.28, in: .device), location: 0.2),
        .init(color: color, location: 0.45),
        .init(color: color.mix(with: shadow, by: 0.45, in: .device), location: 1),
      ]),
      center: CGPoint(x: box.minX + box.width * 0.35, y: box.minY + box.height * 0.27),
      startRadius: 0, endRadius: (box.width + box.height) * 0.43)
  }
  private static func path(_ data: String) -> Path {
    if let known = paths[data] { return known }
    let path = outline(data)
    paths[data] = path
    return path
  }
  // Animated frames are unique and must never enter the still artwork cache.
  nonisolated static func outline(_ data: String) -> Path {
    var path = Path()
    for step in InternMascots.steps(data) {
      switch step {
      case .move(let point): path.move(to: point)
      case .line(let point): path.addLine(to: point)
      case .curve(let a, let b, let point): path.addCurve(to: point, control1: a, control2: b)
      case .close: path.closeSubpath()
      }
    }
    return path
  }
  /// Parsed outlines; the art is a fixed, small set.
  @MainActor private static var paths: [String: Path] = [:]
}

extension Color {
  init(hex: UInt32) {
    self.init(
      red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255,
      blue: Double(hex & 0xff) / 255)
  }
}

/// A thread's status in the same small slot everywhere it is listed.
struct InternThreadMark: View {
  let rank: InternThreadRank
  var body: some View {
    Group {
      switch rank {
      case .working: ProgressView().controlSize(.mini)
      case .needsYou: Circle().fill(.orange).frame(width: 7, height: 7)
      case .queued:
        Image(systemName: "clock").font(.system(size: 11, weight: .medium))
          .foregroundStyle(.secondary)
      case .idle:
        Circle().strokeBorder(Color.secondary.opacity(0.5), lineWidth: 1.2)
          .frame(width: 8, height: 8)
      }
    }
    .frame(width: 16, height: 16)
    .accessibilityElement()
    .accessibilityLabel(rank.label)
  }
}

/// The count of things waiting on the user, in the app's warning colour.
struct InternNeedsYouBadge: View {
  let count: Int
  var body: some View {
    Text("\(count)").font(.system(size: 12, weight: .semibold)).monospacedDigit()
      .foregroundStyle(.white)
      .padding(.horizontal, 6).frame(minWidth: 20, minHeight: 20)
      .background(Color.orange, in: Capsule())
      .accessibilityLabel(
        count == 1 ? "1 thing waiting for you" : "\(count) things waiting for you")
  }
}

extension InternStatus {
  var label: String {
    switch self {
    case .active: return "Active"
    case .paused: return "Paused"
    case .stopped: return "Stopped"
    case .archived: return "Archived"
    }
  }
  var tint: Color {
    switch self {
    case .active: return .green
    case .paused: return .orange
    case .stopped, .archived: return .secondary
    }
  }
}

extension InternIssuePriority {
  var symbol: String {
    switch self {
    case .urgent: return "exclamationmark.square.fill"
    case .high: return "chart.bar.fill"
    case .normal: return "chart.bar"
    case .low: return "minus"
    }
  }
  var tint: Color {
    switch self {
    case .urgent: return .orange
    case .high, .normal: return .primary.opacity(0.7)
    case .low: return .secondary
    }
  }
}

extension InternIssueStatus {
  var symbol: String {
    switch self {
    case .backlog: return "circle.dashed"
    case .todo: return "circle"
    case .inProgress: return "circle.lefthalf.filled"
    case .needsYou: return "questionmark.circle.fill"
    case .blocked: return "exclamationmark.circle"
    case .inReview: return "eye.circle"
    case .done: return "checkmark.circle.fill"
    case .canceled: return "xmark.circle"
    }
  }
  var tint: Color {
    switch self {
    case .needsYou: return .orange
    case .inProgress: return .yellow
    case .inReview: return .green
    case .blocked: return .red
    case .done: return .purple
    case .backlog, .todo, .canceled: return .secondary
    }
  }
}

/// Unix milliseconds as "5 min ago".
func internRelativeTime(_ milliseconds: Int64) -> String {
  let date = Date(timeIntervalSince1970: TimeInterval(milliseconds) / 1000)
  if abs(date.timeIntervalSinceNow) < 60 { return "Just now" }
  return date.formatted(.relative(presentation: .named, unitsStyle: .abbreviated))
}

/// A harness id as people say it: `claude-code` is "Claude Code".
func internHarnessName(_ id: String) -> String {
  switch id.lowercased() {
  case "claude-code", "claude": return "Claude Code"
  case "codex": return "Codex"
  case "opencode": return "OpenCode"
  case "oh-my-pi": return "Oh My Pi"
  default:
    return id.split(separator: "-").map { $0.prefix(1).uppercased() + $0.dropFirst() }
      .joined(separator: " ")
  }
}
