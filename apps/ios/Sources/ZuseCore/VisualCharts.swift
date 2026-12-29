import Foundation

/// A chart in an agent's visual, laid out as `plan_chart` in crates/ui/src/visuals.rs does.
public struct VisualChart: Equatable, Sendable {
  public enum Kind: String, Sendable {
    case bar = "Bar"
    case line = "Line"
    case area = "Area"
    case scatter = "Scatter"
  }
  public struct Series: Equatable, Sendable {
    public let name: String
    public let color: VisualColor
    public let values: [Double?]
    public let points: [CGPoint]
  }
  public enum Mark: Equatable, Sendable {
    case bar(CGRect, radius: Double, VisualColor)
    case dot(Dot)
    case line([CGPoint], VisualColor)
    case area([CGPoint], VisualColor)
  }
  public struct Dot: Equatable, Sendable {
    public let at: CGPoint
    public let radius: Double
    public let color: VisualColor
    public let series: Int
    public let index: Int
  }
  /// `align` is where `at` falls along the words; `middle` centers them on it instead of hanging
  /// from it.
  public struct Label: Equatable, Sendable {
    public let text: String
    public let at: CGPoint
    public let align: VisualAlign
    public let middle: Bool
  }
  public struct Plan: Equatable, Sendable {
    public let plot: CGRect
    /// The ends of each gridline.
    public fileprivate(set) var grid: [[CGPoint]] = []
    public fileprivate(set) var labels: [Label] = []
    public fileprivate(set) var marks: [Mark] = []
    public let low: Double
    public let high: Double
    public let count: Int
  }

  public let kind: Kind
  public let height: Double
  public let labels: [String]
  public let series: [Series]
  public let stacked: Bool
  public let horizontal: Bool
  let min: Double?
  let max: Double?
  public let format: VisualFormat
  public let xFormat: VisualFormat
  let legend: Bool

  static let gap = 8.0

  init?(_ value: JSONValue) {
    guard let kind = value["kind"].string.flatMap(Kind.init(rawValue:)) else { return nil }
    self.kind = kind
    height = Swift.min(Swift.max(value["height"].double ?? 200, 40), 720)
    labels = value["x"].array.map { $0.string ?? "" }
    series = value["series"].array.enumerated().map { index, one in
      Series(
        name: one["name"].string ?? "", color: VisualColor(one["color"]) ?? .chart(index),
        values: one["values"].array.map(\.double),
        points: one["points"].array.compactMap { point in
          guard point.array.count == 2, let x = point.array[0].double,
            let y = point.array[1].double
          else { return nil }
          return CGPoint(x: x, y: y)
        })
    }
    stacked = value["stacked"].bool
    horizontal = value["horizontal"].bool
    min = value["y_min"].double
    max = value["y_max"].double
    format = VisualFormat(value["format"])
    xFormat = VisualFormat(value["x_format"])
    legend = value["legend"] != .bool(false)
  }

  var count: Int { Swift.max(1, labels.count, series.map(\.values.count).max() ?? 0) }
  private var sideways: Bool { kind == .bar && horizontal }
  public var showsLegend: Bool {
    legend && series.count > 1 && series.contains { !$0.name.isEmpty }
  }

  /// What a screen reader says for it.
  public func summary(_ plan: Plan) -> String {
    let names = series.enumerated()
      .map { $1.name.isEmpty ? "series \($0 + 1)" : $1.name }.joined(separator: ", ")
    return "\(kind.rawValue) chart of \(names), values from \(format.format(plan.low)) to "
      + format.format(plan.high)
  }

  /// Lays the chart out in `width` by its height. `measure` is a label's width, `line` its height.
  public func plan(width: Double, line: Double = 16, measure: (String) -> Double) -> Plan {
    let gap = Self.gap
    let (rawLow, rawHigh) = range()
    let (low, high, ticks) = Self.domain(rawLow, rawHigh, zero: kind != .scatter)
    let across = series.flatMap(\.points).map { Double($0.x) }
    let (xLow, xHigh, xTicks) =
      kind == .scatter
      ? Self.domain(across.min() ?? .nan, across.max() ?? .nan, zero: false) : (0, 1, [])
    let widest = labels.map(measure).max() ?? 0
    let left =
      (sideways
        ? Swift.min(widest, width * 0.35) : ticks.map { measure(format.format($0)) }.max() ?? 0)
      + gap
    let right: Double = sideways || kind == .scatter ? 12 : 4
    let plot = CGRect(
      x: left, y: line / 2, width: Swift.max(0, width - left - right),
      height: Swift.max(0, height - line * 1.5 - gap / 2))
    var plan = Plan(plot: plot, low: low, high: high, count: count)
    guard plot.width > 4, plot.height > 4 else { return plan }
    let under = plot.maxY + gap / 2
    func y(_ value: Double) -> Double { plot.maxY - plot.height * (value - low) / (high - low) }
    func x(_ value: Double) -> Double { plot.minX + plot.width * (value - low) / (high - low) }
    for tick in ticks {
      let text = format.format(tick)
      if sideways {
        plan.grid.append([CGPoint(x: x(tick), y: plot.minY), CGPoint(x: x(tick), y: plot.maxY)])
        plan.labels.append(
          Label(text: text, at: CGPoint(x: x(tick), y: under), align: .center, middle: false))
      } else {
        plan.grid.append([CGPoint(x: plot.minX, y: y(tick)), CGPoint(x: plot.maxX, y: y(tick))])
        plan.labels.append(
          Label(text: text, at: CGPoint(x: plot.minX - gap, y: y(tick)), align: .end, middle: true))
      }
    }
    // Labels that would touch are thinned out.
    let step =
      sideways || kind == .scatter
      ? 1 : Swift.max(1, Int(((widest + 12) / Swift.max(1, plot.width / Double(count))).rounded(.up)))
    switch kind {
    case .bar: bars(&plan, x: x, y: y, step: step, under: under)
    case .scatter:
      func along(_ value: Double) -> Double {
        plot.minX + plot.width * (value - xLow) / (xHigh - xLow)
      }
      for tick in xTicks {
        plan.grid.append([
          CGPoint(x: along(tick), y: plot.minY), CGPoint(x: along(tick), y: plot.maxY),
        ])
        plan.labels.append(
          Label(
            text: xFormat.format(tick), at: CGPoint(x: along(tick), y: under), align: .center,
            middle: false))
      }
      for (index, one) in series.enumerated() {
        for (at, point) in one.points.enumerated() {
          plan.marks.append(
            .dot(
              Dot(
                at: CGPoint(x: along(point.x), y: y(point.y)), radius: 3.5, color: one.color,
                series: index, index: at)))
        }
      }
    case .line, .area: lines(&plan, y: y, step: step, under: under)
    }
    return plan
  }

  private func lines(_ plan: inout Plan, y: (Double) -> Double, step: Int, under: Double) {
    let base = y(Swift.min(Swift.max(0, plan.low), plan.high))
    for (index, one) in series.enumerated() {
      var run: [CGPoint] = []
      var first = 0
      // A missing value breaks the line.
      func close() {
        if run.count == 1 {
          plan.marks.append(
            .dot(Dot(at: run[0], radius: 2.5, color: one.color, series: index, index: first)))
        } else if let start = run.first, let end = run.last {
          if kind == .area {
            let floor = [CGPoint(x: end.x, y: base), CGPoint(x: start.x, y: base)]
            plan.marks.append(.area(run + floor, one.color))
          }
          plan.marks.append(.line(run, one.color))
        }
        run = []
      }
      for (at, value) in one.values.enumerated() {
        if let value {
          if run.isEmpty { first = at }
          run.append(CGPoint(x: along(plan.plot, at), y: y(value)))
        } else {
          close()
        }
      }
      close()
    }
    for (index, text) in labels.prefix(count).enumerated() where index % step == 0 {
      let align: VisualAlign =
        count > 1 && index == 0 ? .start : count > 1 && index == count - 1 ? .end : .center
      plan.labels.append(
        Label(
          text: text, at: CGPoint(x: along(plan.plot, index), y: under), align: align, middle: false
        ))
    }
  }

  private func bars(
    _ plan: inout Plan, x: (Double) -> Double, y: (Double) -> Double, step: Int, under: Double
  ) {
    let plot = plan.plot
    let band = (sideways ? plot.height : plot.width) / Double(count)
    let groups = stacked ? 1 : Swift.max(1, series.count)
    let inner = band * 0.72
    let bar = Swift.max(1, inner / Double(groups))
    let thick = Swift.max(1, bar - (groups > 1 ? 1 : 0))
    for at in 0..<count {
      let start = band * Double(at) + (band - inner) / 2
      var above = 0.0
      var below = 0.0
      for (index, one) in series.enumerated() {
        guard at < one.values.count, let value = one.values[at] else { continue }
        let from: Double
        let to: Double
        if !stacked {
          (from, to) = (Swift.min(Swift.max(0, plan.low), plan.high), value)
        } else if value >= 0 {
          (from, to) = (above, above + value)
          above = to
        } else {
          (from, to) = (below, below + value)
          below = to
        }
        let offset = start + (stacked ? 0 : bar * Double(index))
        let (a, b) = sideways ? (x(from), x(to)) : (y(from), y(to))
        let rect =
          sideways
          ? CGRect(x: Swift.min(a, b), y: plot.minY + offset, width: abs(b - a), height: thick)
          : CGRect(x: plot.minX + offset, y: Swift.min(a, b), width: thick, height: abs(b - a))
        plan.marks.append(.bar(rect, radius: stacked ? 0 : 2, one.color))
      }
    }
    for (index, text) in labels.prefix(count).enumerated() {
      let center = band * (Double(index) + 0.5)
      if sideways {
        plan.labels.append(
          Label(
            text: text, at: CGPoint(x: plot.minX - Self.gap, y: plot.minY + center), align: .end,
            middle: true))
      } else if index % step == 0 {
        plan.labels.append(
          Label(
            text: text, at: CGPoint(x: plot.minX + center, y: under), align: .center, middle: false)
        )
      }
    }
  }

  /// Where a line's sample stands across the plot.
  public func along(_ plot: CGRect, _ index: Int) -> Double {
    count <= 1 ? plot.midX : plot.minX + plot.width * Double(index) / Double(count - 1)
  }

  /// The label under a finger: the band of a bar, the nearest sample of a line.
  public func index(_ plan: Plan, at point: CGPoint) -> Int? {
    guard kind != .scatter, plan.plot.width > 0, plan.plot.height > 0 else { return nil }
    let along =
      sideways
      ? (point.y - plan.plot.minY) / plan.plot.height
      : (point.x - plan.plot.minX) / plan.plot.width
    let index =
      kind == .bar || count <= 1
      ? (along * Double(count)).rounded(.down) : (along * Double(count - 1)).rounded()
    return Int(Swift.min(Swift.max(index, 0), Double(count - 1)))
  }

  /// The scatter point nearest a finger, within reach of it.
  public func nearest(_ plan: Plan, to point: CGPoint) -> Dot? {
    guard kind == .scatter else { return nil }
    func distance(_ dot: Dot) -> Double { hypot(dot.at.x - point.x, dot.at.y - point.y) }
    return plan.marks.compactMap { if case .dot(let dot) = $0 { dot } else { nil } }
      .min { distance($0) < distance($1) }.flatMap { distance($0) < 32 ? $0 : nil }
  }

  private func range() -> (Double, Double) {
    let values: [Double]
    if kind == .scatter {
      values = series.flatMap(\.points).map { Double($0.y) }
    } else if stacked {
      values = (0..<count).flatMap { at in
        let column = series.compactMap { at < $0.values.count ? $0.values[at] : nil }
        return [
          column.filter { $0 < 0 }.reduce(0, +), column.filter { $0 >= 0 }.reduce(0, +),
        ]
      }
    } else {
      values = series.flatMap(\.values).compactMap { $0 }
    }
    return (min ?? values.min() ?? .nan, max ?? values.max() ?? .nan)
  }

  /// Round values between `low` and `high`, about `count` of them.
  static func ticks(_ low: Double, _ high: Double, count: Int = 4) -> [Double] {
    guard low.isFinite, high.isFinite, high > low else { return low.isFinite ? [low] : [] }
    let step = step(low, high, count)
    let digits = pow(10, Swift.max(0, -floor(log10(step))))
    var ticks: [Double] = []
    var at = (low / step).rounded(.up) * step
    while at <= high + step * 1e-9, ticks.count < 100 {
      ticks.append(((at / step).rounded() * step * digits).rounded() / digits + 0)
      at += step
    }
    return ticks
  }

  private static func step(_ low: Double, _ high: Double, _ count: Int) -> Double {
    let raw = (high - low) / Double(count)
    let magnitude = pow(10, floor(log10(raw)))
    let scale = raw / magnitude
    return magnitude * (scale < 1.5 ? 1 : scale < 3 ? 2 : scale < 7 ? 5 : 10)
  }

  /// The axis for values between two: its ends on round values, and the values between.
  private static func domain(_ from: Double, _ to: Double, zero: Bool) -> (Double, Double, [Double])
  {
    guard from.isFinite, to.isFinite else { return (0, 1, [0, 1]) }
    var low = Swift.min(from, to)
    var high = Swift.max(from, to)
    if zero {
      low = Swift.min(low, 0)
      high = Swift.max(high, 0)
    }
    if high - low < 1e-12 { high = low + Swift.max(abs(low), 1) }
    let step = step(low, high, 4)
    low = (low / step + 1e-9).rounded(.down) * step
    high = (high / step - 1e-9).rounded(.up) * step
    return (low, high, ticks(low, high))
  }
}
