import Foundation

public enum ComputerName {
  /// What computers without a name were once saved and linked as.
  public static let placeholder = "Computer"
  /// A name that tells a computer apart, or nil for a missing one or the placeholder.
  public static func known(_ name: String?) -> String? {
    guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty,
      name != placeholder
    else { return nil }
    return name
  }
}

/// Credentials are encoded only into the device's Keychain by the application.
public struct RemoteConnection: Codable, Identifiable, Equatable, Sendable {
  public var address: String
  public var token: String
  public var pairingLink: String?
  public var certificatePin: String?
  public var environmentID: String?
  public var label: String?
  /// Set when the computer was added over SSH. Older saved entries decode without it.
  public var ssh: SSHAccess?
  /// When this device last had a working connection, for "last connected 5 min ago".
  public var lastConnectedAt: Date?
  /// The route the last connection used, for status and reachability tips.
  public var lastRoute: RouteKind?
  /// Every route the link knows to this computer. Older saved entries decode without it.
  public var routes: [ComputerRoute]?
  public var id: String {
    // The endpoint distinguishes separate transports to the same environment.
    // Tokens never participate in display names, identities, or archive paths.
    guard var url = URLComponents(string: address) else { return address }
    url.query = nil
    url.fragment = nil
    url.user = nil
    url.password = nil
    return url.string ?? address
  }
  /// Host and port, without the invitation the path names.
  public var endpoint: String? {
    guard let url = URLComponents(string: address), let host = url.host?.lowercased() else {
      return nil
    }
    // A tunnel's address is this device's end of it.
    if ssh?.tunnel == true { return nil }
    let port = url.port ?? (["wss", "https"].contains(url.scheme ?? "") ? 443 : 80)
    return "\(host):\(port)"
  }
  public var displayName: String {
    ComputerName.known(label) ?? URLComponents(string: address)?.host ?? ComputerName.placeholder
  }
  public var transportName: String {
    if ssh?.tunnel == true { return "SSH tunnel" }
    if let lastRoute { return lastRoute.label }
    let host = URLComponents(string: address)?.host?.lowercased() ?? ""
    if RouteKind.isTailnet(host) { return "Tailscale" }
    if PairingLink.isPrivateHost(host) { return "Local network" }
    return "Remote"
  }
  /// The route a connection most likely uses, from what it used last or its address.
  public var expectedRoute: RouteKind? {
    if let lastRoute { return lastRoute }
    guard let host = URLComponents(string: address)?.host else { return nil }
    return RouteKind.classify(host: host)
  }
  /// The saved routes, or the pairing's own address before the first connection reports any.
  public var knownRoutes: [ComputerRoute] {
    if let routes, !routes.isEmpty { return routes }
    guard let host = URLComponents(string: address)?.host else { return [] }
    return [ComputerRoute(kind: RouteKind.classify(host: host), address: RouteKind.bare(host))]
  }
  public func unreachableTip(
    tailscale: Bool, onWiFi: Bool? = nil, onCellular: Bool? = nil
  ) -> String? {
    ComputerStatusText.unreachableTip(
      routes: Set(knownRoutes.map(\.kind)), name: displayName, tailscale: tailscale,
      usesSSH: ssh?.tunnel == true, onWiFi: onWiFi, onCellular: onCellular)
  }
  /// How this device was introduced to the computer.
  public var connectedThrough: String {
    if let ssh { return "SSH " + ssh.target.display }
    if pairingLink != nil { return "Pairing link" }
    return token.isEmpty ? "Local connection" : "Connection token"
  }
  public init(
    address: String, token: String, certificatePin: String? = nil,
    environmentID: String? = nil, label: String? = nil, pairingLink: String? = nil,
    ssh: SSHAccess? = nil
  ) {
    self.ssh = ssh
    self.address = address
    self.token = token
    self.pairingLink = pairingLink
    self.certificatePin = certificatePin
    self.environmentID = environmentID
    self.label = label
  }
  public func validated() throws -> RemoteConnection {
    guard let url = URL(string: address), url.fragment == nil,
      URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems?.contains(where: {
        $0.name == "token"
      }) != true
    else { throw ClientError("Enter the endpoint without a token or pairing code in the address.") }
    try PairingLink.validate(url, webSocket: true)
    if certificatePin != nil && url.scheme != "wss" {
      throw ClientError("A pinned computer requires a secure WebSocket connection.")
    }
    return self
  }
}

public enum ConnectionProfiles {
  public static func saving(_ connection: RemoteConnection, in profiles: [RemoteConnection])
    -> [RemoteConnection]
  {
    // Pairing the same computer again (same SSH target, or the same engine at a new address
    // after a network change) replaces its older invitation, also one that never got to say
    // which computer it is for.
    var result = profiles.filter {
      $0.id != connection.id
        && (connection.ssh == nil || $0.ssh?.target != connection.ssh?.target)
        && (connection.environmentID == nil || $0.environmentID != connection.environmentID)
        && ($0.environmentID != nil || $0.endpoint == nil || $0.endpoint != connection.endpoint)
    }
    result.insert(connection, at: 0)
    return result
  }
  /// The account's computers that aren't paired too. A paired computer is one computer with one
  /// more way to reach it, so it is listed once.
  public static func unpaired(
    _ environments: [RemoteEnvironment], besides profiles: [RemoteConnection]
  ) -> [RemoteEnvironment] {
    let paired = Set(profiles.compactMap(\.environmentID))
    return environments.filter { !paired.contains($0.id) }
  }
}

/// A computer as the list shows it, to tell when an older entry of one is still around.
public struct ListedComputer: Equatable, Sendable {
  public let key: String
  public let name: String
  /// Host and port it was paired at.
  public let endpoint: String?
  public let connected: Bool
  public init(key: String, name: String, endpoint: String? = nil, connected: Bool) {
    self.key = key
    self.name = name
    self.endpoint = endpoint
    self.connected = connected
  }

  /// Entries that look like an earlier life of a connected computer, by key, with that computer's
  /// key: set up again it has a new identity, so its old entry never connects again. Two computers
  /// can share a name, so this is only ever a suggestion.
  public static func outdated(_ computers: [ListedComputer]) -> [String: String] {
    var result: [String: String] = [:]
    for old in computers where !old.connected {
      let match = computers.first {
        $0.connected
          && ($0.comparableName.map { $0 == old.comparableName } == true
            || $0.endpoint != nil && $0.endpoint == old.endpoint)
      }
      if let match { result[old.key] = match.key }
    }
    return result
  }
  private var comparableName: String? {
    guard var name = ComputerName.known(name)?.lowercased() else { return nil }
    if name.hasSuffix(".local") { name.removeLast(6) }
    return name
  }
}
