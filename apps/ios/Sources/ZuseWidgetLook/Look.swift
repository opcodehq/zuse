#if canImport(SwiftUI)
  import SwiftUI

  /// The look of Zuse's widgets: a near-black card in light and dark, tiles on it, and color only
  /// for work: citron for what is done, orange for what needs a person.
  public enum Look {
    public static let card = Color(red: 13 / 255, green: 13 / 255, blue: 12 / 255)
    static let tile = Color(red: 28 / 255, green: 28 / 255, blue: 26 / 255)
    public static let text = Color(red: 251 / 255, green: 251 / 255, blue: 244 / 255)
    public static let quiet = Color(red: 155 / 255, green: 155 / 255, blue: 144 / 255)
    /// Text on a color.
    public static let ink = Color(red: 20 / 255, green: 20 / 255, blue: 19 / 255)
    public static let citron = Color(red: 230 / 255, green: 244 / 255, blue: 81 / 255)
    public static let orange = Color(red: 255 / 255, green: 159 / 255, blue: 46 / 255)
    public static let red = Color(red: 255 / 255, green: 125 / 255, blue: 110 / 255)
    public static let green = Color(red: 95 / 255, green: 220 / 255, blue: 147 / 255)
  }

  /// How much of a tile is filled: solid up to `done`, dotted for what is being done now.
  public struct Fill: Equatable, Sendable {
    let done: CGFloat
    let next: CGFloat
    let color: Color
    /// Dots all along, for work nobody can say the length of.
    let endless: Bool

    public init(_ done: Double, next: Double = 0, _ color: Color) {
      self.done = min(max(done, 0), 1)
      self.next = min(max(next, 0), 1 - self.done)
      self.color = color
      endless = false
    }
    private init(endless color: Color) {
      done = 0
      next = 1
      self.color = color
      endless = true
    }
    public static func endless(_ color: Color) -> Fill { Fill(endless: color) }
  }

  extension Look {
    /// The side of a dot.
    fileprivate static let dot: CGFloat = 3
    /// When a dot of a four by four square shows: the higher, the denser it has to be there.
    fileprivate static let pattern: [CGFloat] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]
      .map { ($0 + 0.5) / 16 }
  }

  /// The dots of a fill, along one axis.
  private struct Dots: Shape {
    let fill: Fill
    let axis: Axis

    func path(in rect: CGRect) -> Path {
      var path = Path()
      let columns = Int((rect.width / Look.dot).rounded(.up))
      let rows = Int((rect.height / Look.dot).rounded(.up))
      let size = Look.dot / (axis == .horizontal ? rect.width : rect.height)
      for row in 0..<max(rows, 0) {
        for column in 0..<max(columns, 0) {
          let place =
            axis == .horizontal ? (CGFloat(column) + 0.5) * size : 1 - (CGFloat(row) + 0.5) * size
          if density(place, size) > Look.pattern[row % 4 * 4 + column % 4] {
            path.addRect(
              CGRect(
                x: rect.minX + CGFloat(column) * Look.dot, y: rect.minY + CGFloat(row) * Look.dot,
                width: Look.dot, height: Look.dot))
          }
        }
      }
      return path
    }
    /// How likely a dot is at `place` of the whole, for one that takes `size` of it.
    private func density(_ place: CGFloat, _ size: CGFloat) -> CGFloat {
      if fill.endless {
        let wave = max(0, sin(place * 15))
        return 0.12 + 0.62 * wave * wave * (0.5 + 0.5 * place)
      }
      // A dot the full part ends in is drawn too, so there is no gap.
      guard place + size / 2 > fill.done, place < fill.done + fill.next else { return 0 }
      return 0.92 - 0.8 * max(0, place - fill.done) / fill.next
    }
  }

  /// Where a tile has text.
  private struct TextPlaces: PreferenceKey {
    static let defaultValue: [Anchor<CGRect>] = []
    static func reduce(value: inout [Anchor<CGRect>], nextValue: () -> [Anchor<CGRect>]) {
      value += nextValue()
    }
  }
  extension View {
    /// Keeps the dots of the tile around it away from this text.
    public func keepsClear() -> some View {
      anchorPreference(key: TextPlaces.self, value: .bounds) { [$0] }
    }
  }

  /// A tile that fills up behind what it says. Text is light on the empty part and dark on the full
  /// one; dots that would run through marked text are left out.
  public struct FillingTile<Content: View>: View {
    private let fill: Fill?
    private let axis: Axis
    private let radius: CGFloat
    private let content: Content
    @Environment(\.isFlat) private var flat

    public init(
      _ fill: Fill?, axis: Axis = .horizontal, radius: CGFloat = 16,
      @ViewBuilder content: () -> Content
    ) {
      self.fill = fill
      self.axis = axis
      self.radius = radius
      self.content = content()
    }

    public var body: some View {
      content.foregroundStyle(Look.text)
        .backgroundPreferenceValue(TextPlaces.self) { texts in
          GeometryReader { tile in
            let size = tile.size
            flat ? AnyView(Look.text.opacity(0.14)) : AnyView(Look.tile)
            if let fill {
              ZStack(alignment: axis == .horizontal ? .leading : .bottom) {
                full(fill, size)
                if fill.next > 0, !texts.contains(where: { crosses(tile[$0], fill, size) }) {
                  Dots(fill: fill, axis: axis).fill(fill.color)
                }
              }
              .frame(width: size.width, height: size.height, alignment: axis == .horizontal ? .leading : .bottom)
              .opacity(flat ? 0.45 : 1)
              .accentable()
            }
          }
        }
        .overlay {
          if let fill, !flat {
            content.foregroundStyle(Look.ink)
              .mask(alignment: axis == .horizontal ? .leading : .bottom) {
                GeometryReader { tile in
                  full(fill, tile.size)
                    .frame(
                      width: tile.size.width, height: tile.size.height,
                      alignment: axis == .horizontal ? .leading : .bottom)
                }
              }
              .accessibilityHidden(true)
          }
        }
        .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
    }
    private func full(_ fill: Fill, _ size: CGSize) -> some View {
      fill.color.frame(
        width: axis == .horizontal ? size.width * fill.done : size.width,
        height: axis == .horizontal ? size.height : size.height * fill.done)
    }
    private func crosses(_ text: CGRect, _ fill: Fill, _ size: CGSize) -> Bool {
      if axis == .horizontal {
        return text.minX < size.width * (fill.done + fill.next) && text.maxX > size.width * fill.done
      }
      return text.minY < size.height * (1 - fill.done)
        && text.maxY > size.height * (1 - fill.done - fill.next)
    }
  }

  /// Only the dots, as a thin bar.
  public struct FillingBar: View {
    let fill: Fill
    let height: CGFloat
    public init(_ fill: Fill, height: CGFloat) {
      self.fill = fill
      self.height = height
    }
    public var body: some View {
      FillingTile(fill, radius: min(5, height / 3)) { Color.clear }
        .frame(height: height).accessibilityHidden(true)
    }
  }

  /// A small square before a line: a step that is done, being done or still ahead.
  public struct StepMark: View {
    public enum Place: Sendable { case done, now, ahead }
    let place: Place
    public init(_ place: Place) { self.place = place }
    public var body: some View {
      Group {
        switch place {
        case .done:
          Look.citron.overlay {
            Image(systemName: "checkmark").font(.system(size: 8, weight: .bold))
              .foregroundStyle(Look.ink)
          }
        case .now: Dots(fill: Fill(0, next: 1, Look.citron), axis: .horizontal).fill(Look.citron)
        case .ahead: Look.text.opacity(0.2)
        }
      }
      .frame(width: 15, height: 15).clipShape(RoundedRectangle(cornerRadius: 2))
    }
  }

  // MARK: - Home Screens without color

  private struct IsFlat: EnvironmentKey { static let defaultValue = false }
  extension EnvironmentValues {
    /// The Home Screen draws widgets in one tint: what was a color has to be a shade.
    var isFlat: Bool {
      get { self[IsFlat.self] }
      set { self[IsFlat.self] = newValue }
    }
  }
  #if os(iOS)
    import WidgetKit

    private struct FollowsTint: ViewModifier {
      @Environment(\.widgetRenderingMode) private var mode
      func body(content: Content) -> some View { content.environment(\.isFlat, mode != .fullColor) }
    }
    extension View {
      /// For a widget's root: follows a Home Screen that is tinted or clear.
      public func followsTint() -> some View { modifier(FollowsTint()) }
      fileprivate func accentable() -> some View { widgetAccentable() }
    }
  #else
    extension View { fileprivate func accentable() -> some View { self } }
  #endif
#endif
