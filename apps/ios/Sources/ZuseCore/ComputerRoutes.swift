import Foundation

#if canImport(Darwin)
  import Darwin
#endif

/// How a paired connection reaches its computer, as the native link reports it.
/// Mirrors the Rust route classes so labels match every other client.
public enum RouteKind: String, Codable, Sendable, CaseIterable {
  case loopback
  case lan
  case tailnet
  case `public`
  case relay

  public var label: String {
    switch self {
    case .loopback: "This computer"
    case .lan: "Local network"
    case .tailnet: "Tailscale"
    case .public: "Direct"
    case .relay: "Relay"
    }
  }

  /// Classifies an address alone. A self-hosted control server (Headscale) hands out the same
  /// ranges as Tailscale, so those addresses are treated as a tailnet too.
  public static func classify(host value: String) -> RouteKind {
    let host = bare(value)
    if isLoopback(host) { return .loopback }
    if isTailnet(host) { return .tailnet }
    if PairingLink.isPrivateHost(host) || isSharedAddressSpace(host) { return .lan }
    return .public
  }

  public static func isLoopback(_ value: String) -> Bool {
    let host = bare(value)
    if host == "localhost" || host.hasSuffix(".localhost") || host == "::1" { return true }
    if let octets = ipv4(host) { return octets[0] == 127 }
    return expandedIPv6(host) == [0, 0, 0, 0, 0, 0, 0, 1]
  }

  public static func isTailnet(_ value: String) -> Bool {
    let host = bare(value)
    if host.hasSuffix(".ts.net") { return true }
    if ipv4(host) != nil { return isSharedAddressSpace(host) }
    guard let groups = expandedIPv6(host) else { return false }
    return groups[0] == 0xfd7a && groups[1] == 0x115c && groups[2] == 0xa1e0
  }

  /// 100.64.0.0/10, the carrier-grade NAT block tailnets use.
  static func isSharedAddressSpace(_ host: String) -> Bool {
    guard let octets = ipv4(host) else { return false }
    return octets[0] == 100 && (64..<128).contains(octets[1])
  }

  static func bare(_ value: String) -> String {
    var host = value.lowercased().trimmingCharacters(in: .whitespaces)
    if host.hasPrefix("[") && host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
    if let zone = host.firstIndex(of: "%") { host = String(host[..<zone]) }
    while host.hasSuffix(".") { host.removeLast() }
    return host
  }

  static func ipv4(_ host: String) -> [Int]? {
    let parts = host.split(separator: ".", omittingEmptySubsequences: false)
    guard parts.count == 4 else { return nil }
    let values = parts.compactMap { part -> Int? in
      guard !part.isEmpty, part.count <= 3, part.allSatisfy(\.isASCII) else { return nil }
      return Int(part)
    }
    guard values.count == 4, values.allSatisfy({ (0...255).contains($0) }) else { return nil }
    return values
  }

  static func expandedIPv6(_ host: String) -> [Int]? {
    guard host.contains(":") else { return nil }
    let halves = host.components(separatedBy: "::")
    guard halves.count <= 2 else { return nil }
    func groups(_ text: String) -> [Int]? {
      if text.isEmpty { return [] }
      let parts = text.split(separator: ":", omittingEmptySubsequences: false)
      var values: [Int] = []
      for part in parts {
        guard (1...4).contains(part.count), let value = Int(part, radix: 16) else { return nil }
        values.append(value)
      }
      return values
    }
    guard let head = groups(halves[0]) else { return nil }
    if halves.count == 1 { return head.count == 8 ? head : nil }
    guard let tail = groups(halves[1]), head.count + tail.count < 8 else { return nil }
    return head + Array(repeating: 0, count: 8 - head.count - tail.count) + tail
  }
}

/// One address a computer answers at. Holds no secrets.
public struct ComputerRoute: Codable, Sendable, Hashable {
  public let kind: RouteKind
  /// The host alone, such as `192.168.1.5`.
  public let address: String
  /// False once it stopped answering on the network this device is on now.
  public let answers: Bool

  public init(kind: RouteKind, address: String, answers: Bool = true) {
    self.kind = kind
    self.address = address
    self.answers = answers
  }
  public init?(kind: RouteKind?, origin: String?, answers: Bool) {
    guard let kind, let origin, let host = URLComponents(string: origin)?.host, !host.isEmpty
    else { return nil }
    self.init(kind: kind, address: RouteKind.bare(host), answers: answers)
  }
  /// As kept between launches, when nothing is known about what answers.
  public var remembered: ComputerRoute { ComputerRoute(kind: kind, address: address) }
}

/// One line of a computer's route list: every address of a kind, best kind first.
public struct ComputerRouteRow: Sendable, Equatable, Identifiable {
  public enum State: Sendable, Equatable { case inUse, saved, noAnswer, needsTailscale, missing }
  public let kind: RouteKind
  public let addresses: [String]
  public let state: State
  public var id: RouteKind { kind }

  /// "192.168.1.5", or "192.168.1.5 and 2 more" for a computer known on several networks.
  public var addressText: String? {
    guard let first = addresses.first else { return nil }
    return addresses.count == 1 ? first : "\(first) and \(addresses.count - 1) more"
  }

  /// `current` is the route in use; `tailscale` is whether this device's own Tailscale is on.
  /// A computer known only on its local network also gets a line saying Tailscale isn't set up.
  public static func rows(_ routes: [ComputerRoute], current: RouteKind?, tailscale: Bool)
    -> [ComputerRouteRow]
  {
    let groups = Dictionary(grouping: routes.filter { $0.kind != .loopback }, by: \.kind)
    var rows = RouteKind.allCases.compactMap { kind -> ComputerRouteRow? in
      guard let group = groups[kind] else { return nil }
      var addresses: [String] = []
      for route in group where !addresses.contains(route.address) {
        addresses.append(route.address)
      }
      let state: State =
        kind == current
        ? .inUse
        : kind == .tailnet && !tailscale
          ? .needsTailscale : group.contains(where: \.answers) ? .saved : .noAnswer
      return ComputerRouteRow(kind: kind, addresses: addresses, state: state)
    }
    if groups[.lan] != nil, groups[.tailnet] == nil {
      rows.append(ComputerRouteRow(kind: .tailnet, addresses: [], state: .missing))
    }
    return rows
  }
}

/// Whether this device's own Tailscale (or Headscale) connection is on.
public enum TailnetPresence {
  public static var isActive: Bool {
    if TailnetManager.shared.enabled && TailnetManager.shared.status().isRunning {
      return true
    }
    #if canImport(Darwin)
      var head: UnsafeMutablePointer<ifaddrs>?
      guard getifaddrs(&head) == 0 else { return false }
      defer { freeifaddrs(head) }
      var next = head
      while let entry = next?.pointee {
        next = entry.ifa_next
        guard let address = entry.ifa_addr, address.pointee.sa_family == UInt8(AF_INET),
          entry.ifa_flags & UInt32(IFF_UP) != 0,
          // Cellular carriers use the same range, on their own interfaces.
          String(cString: entry.ifa_name).hasPrefix("utun")
        else { continue }
        var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard
          getnameinfo(
            address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0,
            NI_NUMERICHOST) == 0
        else { continue }
        let text = String(
          decoding: host.prefix { $0 != 0 }.map(UInt8.init(bitPattern:)), as: UTF8.self)
        if RouteKind.isSharedAddressSpace(text) { return true }
      }
    #endif
    return false
  }
}

/// A native invitation link, `<origin>/#pair=<base64url json>`, and where it points.
public struct InvitationLink: Sendable, Equatable {
  public static let loopbackOnlyMessage =
    "This link only works on that computer. On it, turn on Settings → Devices → Direct connections, or run `zuse serve --lan`, then create a new link."

  public let link: String
  public let scheme: String
  /// The host as written in the origin, without IPv6 brackets.
  public let host: String
  public let port: Int
  public var kind: RouteKind { RouteKind.classify(host: host) }
  /// Only reachable on the computer that created it, unless something forwards the port.
  public var isLoopback: Bool { kind == .loopback }

  public init(_ value: String) throws {
    let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
    guard PairingLink.isNativeInvitation(trimmed), let url = URLComponents(string: trimmed),
      let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
      let host = url.host, !host.isEmpty, url.user == nil, url.password == nil
    else { throw ClientError("This is not a Zuse invitation link.") }
    let port = url.port ?? (scheme == "https" ? 443 : 80)
    guard (1...65535).contains(port) else {
      throw ClientError("This invitation has an invalid port.")
    }
    link = trimmed
    self.scheme = scheme
    self.host = RouteKind.bare(host)
    self.port = port
  }

  /// The same invitation through another origin, such as a local SSH forward.
  /// Noise authenticates the computer, so the route is only a pipe.
  public func rewritingOrigin(host newHost: String = "127.0.0.1", port newPort: Int) -> String {
    guard var url = URLComponents(string: link) else { return link }
    url.scheme = "http"
    url.host = newHost
    url.port = newPort
    url.path = "/"
    url.query = nil
    return url.string ?? link
  }

  /// The last invitation link in free text, such as pasted messages or command output.
  public static func extract(from text: String) -> String? {
    guard
      let expression = try? NSRegularExpression(
        pattern: #"https?://[^\s"'<>]+#pair=[A-Za-z0-9_\-]+(?:&via=[A-Za-z0-9_\-]+)?"#)
    else { return nil }
    let range = NSRange(text.startIndex..<text.endIndex, in: text)
    guard let match = expression.matches(in: text, range: range).last,
      let found = Range(match.range, in: text)
    else { return nil }
    return String(text[found])
  }
}
