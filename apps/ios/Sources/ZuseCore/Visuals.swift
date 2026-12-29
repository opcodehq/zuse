import Foundation

/// An agent's visual as its computer renders it (`zuse_visual::Node`): a tree of plain elements the
/// phone draws with its own controls. `path` finds a node again in the next tree.
public struct VisualNode: Equatable, Sendable, Identifiable {
  public let kind: VisualKind
  public let path: String
  /// A width the script chose, inside a row.
  public let width: Double?
  /// Takes the row's spare width.
  public let grows: Bool
  public var id: String { path }

  public init(_ kind: VisualKind, path: String, width: Double? = nil, grows: Bool = false) {
    self.kind = kind
    self.path = path
    self.width = width
    self.grows = grows
  }

  public var children: [VisualNode] {
    switch kind {
    case .stack(let stack): stack.children
    case .grid(_, _, let children): children
    case .table(let table): table.rows.flatMap { $0 }
    default: []
    }
  }

  /// Fills a row's spare width: asked to, or has no width of its own.
  public var fluid: Bool {
    guard width == nil else { return false }
    switch kind {
    case .slider, .chart, .canvas, .table, .image, .unsupported, .rule: return true
    default: return grows
    }
  }

  /// The narrowest this still reads at, beside what its words need. A row or grid with less
  /// breaks up.
  public var least: Double {
    if let width { return width }
    switch kind {
    case .chart, .canvas, .unsupported: return 150
    case .slider: return 120
    case .image: return 96
    case .table(let table): return Double(table.width) * 56
    case .stack, .grid: return children.map(\.least).max() ?? 0
    default: return 0
    }
  }

  public func at(_ path: String) -> VisualNode? {
    if path == self.path { return self }
    return children.first { path == $0.path || path.hasPrefix($0.path + "/") }?.at(path)
  }

  public func any(_ test: (VisualNode) -> Bool) -> Bool {
    test(self) || children.contains { $0.any(test) }
  }

  var draws: Bool {
    any { if case .canvas = $0.kind { true } else { false } }
  }

  /// The handler `argument` goes to, when this node takes such an argument.
  public func handler(_ argument: VisualArgument) -> Int? {
    switch (kind, argument) {
    case (.button(_, let onClick, _), .none): onClick
    case (.stack(let stack), .none): stack.onClick
    case (.tabs(let options, _, let onChange), .text(let value)):
      options.contains(value) ? onChange : nil
    case (.toggle(_, _, let onChange), .bool): onChange
    case (.slider(let slider), .number(let value)):
      (slider.min...slider.max).contains(value) ? slider.onChange : nil
    case (.canvas(let canvas), .point): canvas.onClick
    default: nil
    }
  }

  /// Reads a tree as a computer sends it. Nil when it isn't one.
  public init?(_ value: JSONValue, path: String = "", depth: Int = 0) {
    guard depth <= 48 else { return nil }
    let name: String
    let body: JSONValue
    switch value["kind"] {
    case .string(let plain): (name, body) = (plain, .null)
    case .object(let fields):
      guard let field = fields.first else { return nil }
      (name, body) = (field.key, field.value)
    default: return nil
    }
    self.init(
      VisualKind(name, body, path: path, depth: depth), path: path,
      width: value["width"].double.map { min(max($0, 0), 4096) }, grows: value["grow"].bool)
  }

  static func nodes(_ list: [JSONValue], path: String, depth: Int) -> [VisualNode] {
    list.enumerated().map { index, child in
      VisualNode(child, path: "\(path)/\(index)", depth: depth + 1)
        ?? VisualNode(.space(0), path: "\(path)/\(index)")
    }
  }
}

public enum VisualAlign: String, Sendable {
  case start = "Start"
  case center = "Center"
  case end = "End"
  init(_ value: JSONValue) { self = value.string.flatMap(Self.init(rawValue:)) ?? .start }
}

public struct VisualStack: Equatable, Sendable {
  public let horizontal: Bool
  public let gap: Double
  public let align: VisualAlign
  /// Start, Center, End or Between.
  public let justify: String
  public let wraps: Bool
  public let onClick: Int?
  public let children: [VisualNode]
}

public struct VisualTable: Equatable, Sendable {
  public struct Column: Equatable, Sendable {
    public let label: String
    public let align: VisualAlign
    public let width: Double?
  }
  public let columns: [Column]
  public let rows: [[VisualNode]]
  public var width: Int { max(columns.count, rows.map(\.count).max() ?? 0) }
}

public struct VisualCanvas: Equatable, Sendable {
  public let height: Double
  public let draw: Int
  public let animates: Bool
  public let onClick: Int?
}

public struct VisualSlider: Equatable, Sendable {
  public let label: String
  public let value: Double
  public let min: Double
  public let max: Double
  public let step: Double
  public let format: VisualFormat
  public let onChange: Int?

  /// The nearest value the slider stops at.
  public func snapped(_ to: Double) -> Double {
    let value = Swift.min(Swift.max(to, min), max)
    return step > 0 ? Swift.min(min + ((value - min) / step).rounded() * step, max) : value
  }

  /// The same control, whatever it is set to.
  func matches(_ other: VisualSlider) -> Bool {
    label == other.label && min == other.min && max == other.max && step == other.step
  }
}

public struct VisualText: Equatable, Sendable {
  public struct Span: Equatable, Sendable {
    public let text: String
    public let style: VisualTextStyle
  }
  public let spans: [Span]
  public let style: VisualTextStyle
  public let align: VisualAlign
  public let truncates: Bool
}

public struct VisualStat: Equatable, Sendable {
  public let value: String
  public let label: String
  public let delta: String?
  public let tone: VisualColor?
}

public struct VisualImage: Equatable, Sendable {
  public let asset: String
  public let alt: String?
  public let height: Double
}

public indirect enum VisualKind: Equatable, Sendable {
  case stack(VisualStack)
  case grid(columns: Int, gap: Double, children: [VisualNode])
  case text(VisualText)
  case rule
  case space(Double)
  case stat(VisualStat)
  case table(VisualTable)
  case chart(VisualChart)
  case canvas(VisualCanvas)
  case button(label: String, onClick: Int?, primary: Bool)
  case tabs(options: [String], value: String, onChange: Int?)
  case toggle(label: String, value: Bool, onChange: Int?)
  case slider(VisualSlider)
  case link(label: String, url: URL?)
  case image(VisualImage)
  /// 3D scenes, shaders, and elements newer than this app.
  case unsupported(String)

  init(_ name: String, _ body: JSONValue, path: String, depth: Int) {
    func size(_ key: String, _ fallback: Double) -> Double {
      min(max(body[key].double ?? fallback, 0), 512)
    }
    func height(_ fallback: Double, least: Double = 40) -> Double {
      min(max(body["height"].double ?? fallback, least), 720)
    }
    switch name {
    case "Stack":
      self = .stack(
        VisualStack(
          horizontal: body["axis"].string == "Horizontal", gap: size("gap", 8),
          align: VisualAlign(body["align"]), justify: body["justify"].string ?? "Start",
          wraps: body["wrap"].bool, onClick: body["on_click"].int,
          children: VisualNode.nodes(body["children"].array, path: path, depth: depth)))
    case "Grid":
      self = .grid(
        columns: min(max(body["columns"].int ?? 1, 1), 12), gap: size("gap", 8),
        children: VisualNode.nodes(body["children"].array, path: path, depth: depth))
    case "Text":
      let style = VisualTextStyle(body)
      self = .text(
        VisualText(
          spans: body["spans"].array.map { span in
            var own = style
            own.weight = VisualTextStyle.weight(span["weight"].string) ?? style.weight
            own.color = VisualColor(span["color"]) ?? style.color
            own.mono = style.mono || span["mono"].bool
            own.italic = style.italic || span["italic"].bool
            return VisualText.Span(text: span["text"].string ?? "", style: own)
          }, style: style, align: VisualAlign(body["align"]), truncates: body["truncate"].bool))
    case "Rule": self = .rule
    case "Space": self = .space(min(max(body.double ?? 8, 0), 720))
    case "Stat":
      self = .stat(
        VisualStat(
          value: body["value"].string ?? "", label: body["label"].string ?? "",
          delta: body["delta"].string.flatMap { $0.isEmpty ? nil : $0 },
          tone: VisualColor(body["tone"])))
    case "Table":
      self = .table(
        VisualTable(
          columns: body["columns"].array.map {
            VisualTable.Column(
              label: $0["label"].string ?? "", align: VisualAlign($0["align"]),
              width: $0["width"].double.map { min(max($0, 0), 4096) })
          },
          rows: body["rows"].array.enumerated().map { index, row in
            VisualNode.nodes(row.array, path: "\(path)/\(index)", depth: depth)
          }))
    case "Chart": self = VisualChart(body).map(VisualKind.chart) ?? .unsupported(name)
    case "Canvas":
      self = .canvas(
        VisualCanvas(
          height: height(200), draw: body["draw"].int ?? 0, animates: body["animate"].bool,
          onClick: body["on_click"].int))
    case "Button":
      self = .button(
        label: body["label"].string ?? "Button", onClick: body["on_click"].int,
        primary: body["primary"].bool)
    case "Tabs":
      self = .tabs(
        options: body["options"].array.compactMap(\.string), value: body["value"].string ?? "",
        onChange: body["on_change"].int)
    case "Toggle":
      self = .toggle(
        label: body["label"].string ?? "", value: body["value"].bool,
        onChange: body["on_change"].int)
    case "Slider":
      let low = body["min"].double ?? 0
      let high = max(low, body["max"].double ?? 1)
      self = .slider(
        VisualSlider(
          label: body["label"].string ?? "",
          value: min(max(body["value"].double ?? low, low), high), min: low, max: high,
          step: max(body["step"].double ?? 0, 0), format: VisualFormat(body["format"]),
          onChange: body["on_change"].int))
    case "Link":
      let url = body["url"].string.flatMap(URL.init(string:))
      self = .link(
        label: body["label"].string ?? "Open link",
        url: ["https", "http"].contains(url?.scheme?.lowercased() ?? "") ? url : nil)
    case "Image":
      self = .image(
        VisualImage(
          asset: body["asset"].string ?? "",
          alt: body["alt"].string.flatMap {
            $0.trimmingCharacters(in: .whitespaces).isEmpty ? nil : $0
          }, height: height(720, least: 1)))
    default: self = .unsupported(name)
    }
  }
}

public struct VisualTextStyle: Equatable, Sendable {
  public var size: Double = 15
  /// The height of a line.
  public var line: Double = 22
  public var weight = 400
  public var color: VisualColor?
  public var mono = false
  public var italic = false

  /// The transcript's type scale, a step up from desktop's: these are read at arm's length.
  init(_ value: JSONValue) {
    (size, line) =
      switch value["size"].string {
      case "Xs": (12, 16)
      case "Sm": (13, 18)
      case "Lg": (16, 23)
      case "Xl": (18, 25)
      case "Xxl": (21, 28)
      default: (15, 22)
      }
    weight = Self.weight(value["weight"].string) ?? 400
    color = VisualColor(value["color"])
    mono = value["mono"].bool
    italic = value["italic"].bool
  }

  static func weight(_ name: String?) -> Int? {
    switch name {
    case "Regular": 400
    case "Medium": 500
    case "Semibold": 600
    case "Bold": 700
    default: nil
    }
  }
}

/// A theme color by name (`Text`, `Accent`, …), one of the chart colors, or a plain RGB value.
public struct VisualToken: Equatable, Sendable {
  public let name: String
  public let index: Int
  public init(_ name: String, _ index: Int = 0) {
    self.name = name
    self.index = index
  }
  init?(_ value: JSONValue) {
    switch value {
    case .string(let name): self.init(name)
    case .object(let fields):
      guard let field = fields.first else { return nil }
      self.init(field.key, field.value.int ?? 0)
    default: return nil
    }
  }
}

public struct VisualColor: Equatable, Sendable {
  public let token: VisualToken
  public let mix: VisualToken?
  public let amount: Double
  public let alpha: Double
  public init(_ token: VisualToken, mix: VisualToken? = nil, amount: Double = 0, alpha: Double = 1)
  {
    self.token = token
    self.mix = mix
    self.amount = amount
    self.alpha = alpha
  }
  init?(_ value: JSONValue) {
    guard let token = VisualToken(value["token"]) else { return nil }
    let mix = value["mix"].array
    self.init(
      token, mix: mix.first.flatMap(VisualToken.init),
      amount: min(max(mix.dropFirst().first?.double ?? 0, 0), 1),
      alpha: min(max(value["alpha"].double ?? 1, 0), 1))
  }
  static func chart(_ index: Int) -> VisualColor { VisualColor(VisualToken("Chart", index)) }

  /// Red, green, blue and opacity to paint, from the `0xRRGGBB` each token is in the theme.
  public func components(_ theme: (VisualToken) -> Int) -> (Double, Double, Double, Double) {
    let base = theme(token)
    let other = mix.map(theme) ?? base
    func channel(_ shift: Int) -> Double {
      let from = Double(base >> shift & 0xFF)
      return (from + (Double(other >> shift & 0xFF) - from) * amount) / 255
    }
    return (channel(16), channel(8), channel(0), alpha)
  }
}

/// How a chart or slider writes a number, as `zuse_visual::NumberFormat` does.
public struct VisualFormat: Equatable, Sendable {
  public var prefix = ""
  public var unit = ""
  public var decimals: Int?
  public init(prefix: String = "", unit: String = "", decimals: Int? = nil) {
    self.prefix = prefix
    self.unit = unit
    self.decimals = decimals
  }
  init(_ value: JSONValue) {
    self.init(
      prefix: value["prefix"].string ?? "", unit: value["unit"].string ?? "",
      decimals: value["decimals"].int.map { min(max($0, 0), 6) })
  }
  public func format(_ value: Double) -> String {
    guard value.isFinite else { return "–" }
    let magnitude = abs(value)
    let places =
      decimals
      ?? (magnitude == 0 || magnitude >= 100 || value.truncatingRemainder(dividingBy: 1) == 0
        ? 0 : magnitude >= 10 ? 1 : 2)
    let text = String(format: "%.\(places)f", value)
    let sign = text.hasPrefix("-") ? "-" : ""
    let digits = text.dropFirst(sign.count)
    let whole = digits.prefix { $0 != "." }
    var grouped = ""
    for (index, digit) in whole.enumerated() {
      if index > 0, (whole.count - index) % 3 == 0 { grouped += "," }
      grouped.append(digit)
    }
    let space = unit.isEmpty || unit.hasPrefix("%") ? "" : " "
    return sign + prefix + grouped + digits.dropFirst(whole.count) + space + unit
  }
}

/// What a control was set to, as the computer takes it.
public enum VisualArgument: Equatable, Sendable {
  case none
  case text(String)
  case bool(Bool)
  case number(Double)
  case point(Double, Double)

  var json: JSONValue {
    switch self {
    case .none: .object(["kind": .string("none")])
    case .text(let value): .object(["kind": .string("text"), "value": .string(value)])
    case .bool(let value): .object(["kind": .string("bool"), "value": .bool(value)])
    case .number(let value): .object(["kind": .string("number"), "value": .number(value)])
    case .point(let x, let y):
      .object(["kind": .string("point"), "value": .array([.number(x), .number(y)])])
    }
  }
}

/// One thing a canvas draws, in its own points from the top left.
public enum VisualDrawing: Equatable, Sendable {
  case fill([CGPoint], VisualColor)
  case stroke([CGPoint], VisualColor, closed: Bool, width: Double, dash: Double?)
  case label(Label)

  public struct Label: Equatable, Sendable {
    public let at: CGPoint
    public let text: String
    /// By desktop's sizes, which is what the script placed it by.
    public let size: Double
    public let weight: Int
    public let mono: Bool
    public let color: VisualColor
    public let align: VisualAlign
    public let baseline: VisualAlign
  }

  init?(_ value: JSONValue) {
    guard case .object(let fields) = value, let (name, body) = fields.first else { return nil }
    let color = VisualColor(body["color"]) ?? VisualColor(VisualToken("Text"))
    if name == "Text" {
      let size: Double =
        switch body["size"].string {
        case "Xs": 11
        case "Sm": 12
        case "Lg": 15
        case "Xl": 16
        case "Xxl": 19
        default: 14
        }
      self = .label(
        Label(
          at: CGPoint(x: body["x"].double ?? 0, y: body["y"].double ?? 0),
          text: body["text"].string ?? "", size: size,
          weight: VisualTextStyle.weight(body["weight"].string) ?? 400, mono: body["mono"].bool,
          color: color, align: VisualAlign(body["align"]), baseline: VisualAlign(body["baseline"])))
      return
    }
    let points = body["points"].array.compactMap { point -> CGPoint? in
      guard point.array.count == 2, let x = point.array[0].double, let y = point.array[1].double
      else { return nil }
      return CGPoint(x: x, y: y)
    }
    guard !points.isEmpty else { return nil }
    switch name {
    case "Fill": self = .fill(points, color)
    case "Stroke":
      self = .stroke(
        points, color, closed: body["closed"].bool, width: body["width"].double ?? 1,
        dash: body["dash"].double.flatMap { $0 > 0 ? $0 : nil })
    default: return nil
    }
  }
}

/// Where a visual's files are on its computer: beside its script, which the message names.
public enum VisualFiles {
  public static func asset(script: String, name: String) -> String? {
    let ending = "-visual.luau"
    let plain =
      !name.isEmpty && name.count <= 64 && !name.hasPrefix(".")
      && name.utf8.allSatisfy {
        (UInt8(ascii: "a")...UInt8(ascii: "z")).contains($0)
          || (UInt8(ascii: "A")...UInt8(ascii: "Z")).contains($0)
          || (UInt8(ascii: "0")...UInt8(ascii: "9")).contains($0) || ".-_".utf8.contains($0)
      }
    guard script.hasSuffix(ending), plain else { return nil }
    return script.dropLast(ending.count) + "-asset-" + name
  }
}

/// A row's children on the lines they fit on.
public enum VisualRows {
  /// One child: the width it would like, the least it reads at, and whether it takes spare width.
  public struct Child: Sendable {
    let ideal: Double
    let least: Double
    let fluid: Bool
    let fixed: Bool
    public init(ideal: Double, least: Double, fluid: Bool, fixed: Bool = false) {
      self.ideal = ideal
      self.least = least
      self.fluid = fluid
      self.fixed = fixed
    }
  }

  /// The width of each child, line by line. A row keeps one line unless it `wraps` or can't.
  public static func lines(_ children: [Child], available: Double, gap: Double, wraps: Bool)
    -> [[Double]]
  {
    guard !children.isEmpty else { return [] }
    let least = children.map { min($0.least, available) }.reduce(0, +)
    if !wraps, least + gap * Double(children.count - 1) <= available {
      return [line(children, available, gap)]
    }
    var lines: [[Double]] = []
    var current: [Child] = []
    var used = 0.0
    for child in children {
      // What takes spare width starts from its least, so several still share a line.
      let want = min(
        available, child.fluid ? max(child.least, 1) : max(child.least, min(child.ideal, available))
      )
      if !current.isEmpty, used + gap + want > available {
        lines.append(line(current, available, gap))
        current = []
        used = 0
      }
      used += want + (current.isEmpty ? 0 : gap)
      current.append(child)
    }
    lines.append(line(current, available, gap))
    return lines
  }

  private static func line(_ children: [Child], _ available: Double, _ gap: Double) -> [Double] {
    let room = max(0, available - gap * Double(children.count - 1))
    let fluid = children.filter(\.fluid)
    let fixed = children.filter(\.fixed).map { min($0.ideal, room) }.reduce(0, +)
    let solid = children.filter { !$0.fluid && !$0.fixed }
    let kept = fluid.map { min($0.least, room) }.reduce(0, +)
    var widths = share(max(0, room - fixed - kept), solid.map(\.ideal))[...]
    let spare = max(0, room - fixed - widths.reduce(0, +))
    return children.map { child in
      if child.fixed { return min(child.ideal, room) }
      return child.fluid ? spare / Double(fluid.count) : widths.removeFirst()
    }
  }

  /// How many of a grid's `columns` fit when each needs `least`.
  public static func columns(_ columns: Int, least: Double, available: Double, gap: Double) -> Int {
    stride(from: columns, to: 1, by: -1).first {
      (available - gap * Double($0 - 1)) / Double($0) >= least
    } ?? 1
  }

  /// Splits a width between columns: small ones keep their size and large ones share the rest.
  public static func share(_ available: Double, _ ideals: [Double]) -> [Double] {
    if ideals.reduce(0, +) <= available { return ideals }
    var widths = ideals
    var room = max(0, available)
    var left = ideals.count
    for index in ideals.indices.sorted(by: { ideals[$0] < ideals[$1] }) {
      widths[index] = min(ideals[index], room / Double(left))
      room -= widths[index]
      left -= 1
    }
    return widths
  }
}

extension JSONValue {
  /// A number that is one.
  var double: Double? {
    if case .number(let value) = self, value.isFinite { return value }
    return nil
  }
}
