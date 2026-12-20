import Foundation

#if canImport(CoreGraphics)
  import CoreGraphics
#endif

/// The Intern mascots. The art, names and colours live in `InternMascotArt.swift`, which the tests
/// of `crates/protocol/src/presentation/intern_mascots` write for every client, so the same saved
/// avatar has the same face everywhere. Only still faces are drawn here.
public enum InternMascots {
  /// A filled outline, as SVG path data with only M, L, C and Z.
  public struct Layer: Sendable, Hashable {
    /// 0xRRGGBB, or nothing for the mascot's own colour.
    public let color: UInt32?
    public let alpha: Double
    public let path: String
    init(_ color: UInt32?, _ alpha: Double, _ path: String) {
      self.color = color
      self.alpha = alpha
      self.path = path
    }
  }
  public struct Mascot: Sendable, Hashable, Identifiable {
    public let id: String
    public let name: String
    /// The mascot, back to front, and the same one asleep.
    public let awake: [Layer]
    public let resting: [Layer]
  }
  public struct Color: Sendable, Hashable, Identifiable {
    public let id: String
    /// 0xRRGGBB
    public let body: UInt32
  }
  public enum Step: Sendable, Equatable {
    case move(CGPoint)
    case line(CGPoint)
    case curve(CGPoint, CGPoint, to: CGPoint)
    case close
  }
  /// The steps of a path in this art.
  public static func steps(_ path: String) -> [Step] {
    var out: [Step] = []
    var numbers: [Double] = []
    var digits = ""
    var command: Character?
    func flush() {
      if let value = Double(digits) { numbers.append(value) }
      digits = ""
      let points = stride(from: 0, to: numbers.count - 1, by: 2).map {
        CGPoint(x: numbers[$0], y: numbers[$0 + 1])
      }
      switch command {
      case "M" where points.count == 1: out.append(.move(points[0]))
      case "L" where points.count == 1: out.append(.line(points[0]))
      case "C" where points.count == 3: out.append(.curve(points[0], points[1], to: points[2]))
      case "Z": out.append(.close)
      default: break
      }
      numbers = []
    }
    for character in path {
      if character.isLetter {
        flush()
        command = character
      } else if character == " " {
        if let value = Double(digits) { numbers.append(value) }
        digits = ""
      } else {
        digits.append(character)
      }
    }
    flush()
    return out
  }

  /// FNV-1a, matching the Rust `hash`, so unsaved avatars look the same everywhere.
  static func hash(_ text: String) -> UInt32 {
    text.utf8.reduce(0x811c_9dc5) { ($0 ^ UInt32($1)) &* 0x0100_0193 }
  }
  public static func defaultAvatar(seed: String) -> InternAvatar {
    let value = hash(seed)
    return InternAvatar(
      mascot: mascots[Int(value % UInt32(defaultMascots))].id,
      color: colors[Int((value >> 8) % UInt32(defaultColors))].id)
  }
  /// Unknown ids fall back to the first of each, so newer avatars still draw.
  public static func resolve(_ avatar: InternAvatar) -> (Mascot, Color) {
    (
      mascots.first { $0.id == avatar.mascot } ?? mascots[0],
      colors.first { $0.id == avatar.color } ?? colors[0]
    )
  }
}
