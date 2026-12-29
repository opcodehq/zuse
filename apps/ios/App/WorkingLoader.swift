import SwiftUI
import ZuseCore

/// The desktop's pixel loader (crates/ui/src/loaders.rs, `retro_loader`): six dithered blocks lit
/// one after another around a 2×3 ring. Still, half lit, with Reduce Motion.
struct WorkingLoader: View {
  @Environment(\.accessibilityReduceMotion) private var still
  @Environment(\.colorScheme) private var scheme
  private static let dots = 3
  private static let period = 0.75
  /// Clockwise place of each block, by row.
  private static let ring = [[0, 1], [5, 2], [4, 3]]
  private static let bayer: [Double] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
  var body: some View {
    TimelineView(.animation(minimumInterval: 1 / 20, paused: still)) { time in
      let phase =
        time.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: Self.period)
        / Self.period
      Canvas { context, _ in
        for (row, blocks) in Self.ring.enumerated() {
          var path = Path()
          for (column, place) in blocks.enumerated() {
            let level = still ? 0.6 : Self.level(phase + Double(place) / 6)
            for y in 0..<Self.dots {
              for x in 0..<Self.dots where level > (Self.bayer[y * 4 + x] + 0.5) / 16 {
                path.addRect(
                  CGRect(
                    x: Double(column) * 4.5 + Double(x), y: Double(row) * 4.5 + Double(y),
                    width: 1, height: 1))
              }
            }
          }
          context.fill(path, with: .color(tints[row]))
        }
      }
    }
    .frame(width: 7.5, height: 12)
    .accessibilityElement().accessibilityLabel("Working")
  }
  /// Full as the light passes, then a faint rest.
  private static func level(_ phase: Double) -> Double {
    let t = phase.truncatingRemainder(dividingBy: 1)
    let dim = 0.1
    if t < 0.45 { return 1 - (1 - dim) * t / 0.45 }
    return t < 0.92 ? dim : dim + (1 - dim) * (t - 0.92) / 0.08
  }
  private var tints: [Color] {
    func color(_ red: Double, _ green: Double, _ blue: Double) -> Color {
      Color(red: red / 255, green: green / 255, blue: blue / 255)
    }
    return scheme == .dark
      ? [color(0x8F, 0xCF, 0xA2), color(0x4B, 0xCB, 0x71), color(0x00, 0x79, 0x2F)]
      : [color(0x12, 0x92, 0x42), color(0x00, 0x6C, 0x28), color(0x00, 0x70, 0x2A)]
  }
}

/// What a chat is doing, in place of its age: working, waiting on you, or stopped by an error.
struct ChatRunMark: View {
  let status: InternRunStatus
  var body: some View {
    Group {
      switch status {
      case .working: WorkingLoader()
      case .awaitingInput:
        Image(systemName: "questionmark.circle").foregroundStyle(.orange)
          .accessibilityLabel("Needs your answer")
      case .errored:
        Image(systemName: "exclamationmark.circle").foregroundStyle(.red)
          .accessibilityLabel("Stopped by an error")
      case .idle: EmptyView()
      }
    }
    .font(.system(size: 13, weight: .medium)).frame(width: 16, height: 16)
  }
}
