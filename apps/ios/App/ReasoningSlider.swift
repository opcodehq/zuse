import SwiftUI
import ZuseCore

/// A model's reasoning levels from least to most, one stop each: a tall track whose fill thickens
/// toward the handle, as on desktop.
struct ReasoningSlider: View {
  typealias Level = ModelProvider.Model.OptionDescriptor.Option
  let levels: [Level]
  let selected: String
  let select: (String) -> Void
  @State private var index: Int
  /// Where the finger holds the handle, from 0 to 1.
  @State private var held: CGFloat?
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  private static let height: CGFloat = 44
  private static let radius: CGFloat = 13
  private static let handle: CGFloat = 20
  /// Where the first and last stops sit.
  private static let inset: CGFloat = 16

  init(levels: [Level], selected: String, select: @escaping (String) -> Void) {
    self.levels = levels
    self.selected = selected
    self.select = select
    _index = State(initialValue: Self.index(of: selected, in: levels))
  }
  private static func index(of level: String, in levels: [Level]) -> Int {
    levels.firstIndex { $0.id == level } ?? 0
  }
  private var last: Int { max(levels.count - 1, 1) }
  private var level: Level { levels[min(max(index, 0), levels.count - 1)] }
  private var fraction: CGFloat { held ?? CGFloat(index) / CGFloat(last) }

  var body: some View {
    VStack(spacing: 10) {
      HStack {
        Text("Reasoning").foregroundStyle(.secondary)
        Spacer()
        Text(level.label).fontWeight(.semibold)
      }
      .font(.system(size: 15))
      GeometryReader { space in
        track(width: space.size.width)
          .contentShape(Rectangle())
          .gesture(
            DragGesture(minimumDistance: 0)
              .onChanged { drag(to: $0.location.x, width: space.size.width) }
              .onEnded { _ in
                withAnimation(reduceMotion ? nil : .snappy(duration: 0.25)) { held = nil }
              })
      }
      .frame(height: Self.height)
    }
    .accessibilityRepresentation {
      Slider(
        value: Binding(get: { Double(index) }, set: { index = Int($0.rounded()) }),
        in: 0...Double(last), step: 1
      ) { Text("Reasoning") }
      .accessibilityValue(level.label).accessibilityIdentifier("reasoning-slider")
    }
    .sensoryFeedback(.selection, trigger: index)
    .onChange(of: selected) { index = Self.index(of: selected, in: levels) }
    // Saved once the handle rests, not at every stop it passes.
    .task(id: index) {
      do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
      commit()
    }
    .onDisappear { commit() }
  }

  private func track(width: CGFloat) -> some View {
    let span = max(width - 2 * Self.inset, 1)
    let center = Self.inset + fraction * span
    return ZStack(alignment: .leading) {
      RoundedRectangle(cornerRadius: Self.radius, style: .continuous).fill(AppTheme.card)
      ForEach(1..<levels.count, id: \.self) { stop in
        Rectangle().fill(Color.primary.opacity(0.22)).frame(width: 1, height: 14)
          .offset(x: Self.inset + CGFloat(stop) / CGFloat(last) * span)
      }
      DitherRamp(color: AppTheme.accent)
        .background(AppTheme.accent.opacity(0.5))
        .frame(width: min(center + Self.handle / 2 + 4, width))
        .clipShape(RoundedRectangle(cornerRadius: Self.radius, style: .continuous))
      RoundedRectangle(cornerRadius: 8, style: .continuous).fill(.white)
        .shadow(color: .black.opacity(0.25), radius: 2, y: 1)
        .frame(width: Self.handle, height: Self.height - 12)
        .offset(x: center - Self.handle / 2)
    }
    .frame(height: Self.height)
  }
  private func drag(to x: CGFloat, width: CGFloat) {
    let span = max(width - 2 * Self.inset, 1)
    let place = min(max((x - Self.inset) / span, 0), 1)
    // A tap glides to its stop; a drag stays under the finger.
    withAnimation(held == nil && !reduceMotion ? .snappy(duration: 0.18) : nil) { held = place }
    index = Int((place * CGFloat(last)).rounded())
  }
  private func commit() {
    // A level the model doesn't list stays until the slider is moved.
    guard level.id != selected, index != Self.index(of: selected, in: levels) else { return }
    select(level.id)
  }
}

/// Ordered-dither cells, sparse at the start and solid at the leading edge.
private struct DitherRamp: View {
  let color: Color
  private static let cell: CGFloat = 2
  /// 4×4 Bayer thresholds.
  private static let thresholds: [CGFloat] = [
    0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5,
  ].map { ($0 + 0.5) / 16 }
  var body: some View {
    Canvas { context, size in
      var cells = Path()
      let columns = Int((size.width / Self.cell).rounded(.up))
      let rows = Int((size.height / Self.cell).rounded(.up))
      for column in 0..<columns {
        let density = 0.15 + 0.85 * pow(CGFloat(column) / CGFloat(max(columns - 1, 1)), 1.4)
        for row in 0..<rows where Self.thresholds[(row % 4) * 4 + column % 4] < density {
          cells.addRect(
            CGRect(
              x: CGFloat(column) * Self.cell, y: CGFloat(row) * Self.cell, width: Self.cell,
              height: Self.cell))
        }
      }
      context.fill(cells, with: .color(color), style: FillStyle(antialiased: false))
    }
  }
}
