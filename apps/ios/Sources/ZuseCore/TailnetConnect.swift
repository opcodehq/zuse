import Foundation

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

/// Connect by name: ask a computer on the same tailnet to let this device pair, without a QR
/// code. The computer shows a confirmation code and, once allowed, hands back a regular
/// invitation link. Plain HTTP is fine here because tailnet traffic is already encrypted, and
/// the computer refuses these requests from outside its tailnet.
public enum TailnetConnect {
  public static let defaultPort = 27657
  public static let pollInterval: Duration = .seconds(2)
  public static let pollTimeout: Duration = .seconds(300)

  public struct HostInfo: Decodable, Sendable, Equatable {
    public let v: Int?
    public let service: String?
    public let name: String?
    public let deviceId: String?
    public let requests: Bool?
  }

  public struct PairRequest: Sendable, Equatable {
    public let id: String
    public let secret: String
    /// The code both screens show, such as `123 456`.
    public let code: String
    /// Present when the computer allowed the request straight away.
    public let link: String?
  }

  public enum Status: Sendable, Equatable {
    case pending
    case approved(link: String)
    case denied
    case expired
  }

  static let invalidAddress =
    "Enter the computer’s Tailscale name, like my-mac or my-mac.tail1234.ts.net, or its 100.x address."

  /// Turns what someone typed (`my-mac`, `my-mac.tail1234.ts.net`, `100.101.102.103:27657`,
  /// `https://my-mac`) into the computer's base URL. Only tailnet and private addresses pass.
  public static func baseURL(_ input: String) throws -> URL {
    var text = input.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    if let range = text.range(of: "://") {
      let scheme = text[..<range.lowerBound]
      guard scheme == "http" || scheme == "https" else { throw ClientError(invalidAddress) }
      text = String(text[range.upperBound...])
    }
    while text.hasSuffix("/") { text.removeLast() }
    // A bare IPv6 address has several colons and no brackets.
    if text.filter({ $0 == ":" }).count > 1, !text.hasPrefix("[") { text = "[\(text)]" }
    guard !text.isEmpty, var components = URLComponents(string: "http://" + text),
      let rawHost = components.host, !rawHost.isEmpty,
      components.user == nil, components.password == nil, components.path.isEmpty,
      components.query == nil, components.fragment == nil,
      components.port.map({ (1...65535).contains($0) }) ?? true
    else { throw ClientError(invalidAddress) }
    let host = RouteKind.bare(rawHost)
    guard isAllowedHost(host) else { throw ClientError(invalidAddress) }
    components.port = components.port ?? defaultPort
    guard let url = components.url else { throw ClientError(invalidAddress) }
    return url
  }

  /// A MagicDNS short name, a `*.ts.net` name, or a tailnet or private address.
  static func isAllowedHost(_ host: String) -> Bool {
    if host.contains(":") {
      return RouteKind.isTailnet(host) || PairingLink.isPrivateHost(host)
    }
    let labels = host.split(separator: ".", omittingEmptySubsequences: false)
    let wellFormed = labels.allSatisfy { label in
      !label.isEmpty && label.count <= 63 && !label.hasPrefix("-") && !label.hasSuffix("-")
        && label.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-") }
    }
    guard wellFormed else { return false }
    if RouteKind.ipv4(host) != nil { return PairingLink.isPrivateHost(host) }
    return labels.count == 1 || host.hasSuffix(".ts.net") || PairingLink.isPrivateHost(host)
  }

  // MARK: Requests

  /// Confirms the address is a Zuse computer that takes connection requests.
  public static func hostInfo(_ base: URL) async throws -> HostInfo {
    var request = URLRequest(url: base.appendingPathComponent(".well-known/zuse/host"))
    // The first connection over a relay can take several seconds.
    request.timeoutInterval = 15
    let (data, status) = try await send(request, base: base)
    return try decodeHost(data, status: status, base: base)
  }

  /// Asks the computer to let this device connect.
  public static func request(_ base: URL, name: String, platform: String) async throws
    -> PairRequest
  {
    var request = URLRequest(url: base.appendingPathComponent("api/pair-requests"))
    request.httpMethod = "POST"
    request.timeoutInterval = 10
    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    request.httpBody = try JSONEncoder().encode(["name": name, "platform": platform])
    let (data, status) = try await send(request, base: base)
    return try decodeRequest(data, status: status)
  }

  /// Where a request stands. The link comes back only once.
  public static func status(_ base: URL, of pending: PairRequest) async throws -> Status {
    let path = pending.id.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? ""
    var request = URLRequest(url: base.appendingPathComponent("api/pair-requests/" + path))
    request.timeoutInterval = 10
    request.setValue("Bearer \(pending.secret)", forHTTPHeaderField: "Authorization")
    let (data, status) = try await send(request, base: base)
    return try decodeStatus(data, status: status)
  }

  /// Polls until the computer allows or declines the request, or it times out.
  /// Brief network drops while waiting are retried.
  public static func waitForLink(
    _ base: URL, request: PairRequest, interval: Duration = pollInterval,
    timeout: Duration = pollTimeout
  ) async throws -> String {
    if let link = request.link { return link }
    let clock = ContinuousClock()
    let deadline = clock.now.advanced(by: timeout)
    while clock.now < deadline {
      try await Task.sleep(for: interval)
      let current: Status
      do {
        current = try await status(base, of: request)
      } catch is Unreachable {
        continue
      }
      switch current {
      case .pending: continue
      case .approved(let link): return link
      case .denied: throw ClientError("The computer declined this request.")
      case .expired: throw ClientError(expiredMessage)
      }
    }
    throw ClientError(expiredMessage)
  }

  static let expiredMessage = "The request timed out before the computer allowed it. Try again."

  // MARK: Decoding

  static func decodeHost(_ data: Data, status: Int, base: URL) throws -> HostInfo {
    guard status == 200, let info = try? JSONDecoder().decode(HostInfo.self, from: data),
      info.service == "zuse"
    else {
      throw ClientError("\(base.host ?? "That address") isn’t running a current version of Zuse.")
    }
    guard info.requests != false else {
      throw ClientError(
        "\(info.name ?? base.host ?? "The computer") isn’t taking connection requests. In Zuse on it, turn on Tailscale under Remote access."
      )
    }
    return info
  }

  static func decodeRequest(_ data: Data, status: Int) throws -> PairRequest {
    let body = try? JSONDecoder().decode(JSONValue.self, from: data)
    guard (200..<300).contains(status), let body else {
      throw ClientError(failureMessage(body, status: status))
    }
    guard let id = body["id"].string, !id.isEmpty, let secret = body["secret"].string,
      !secret.isEmpty
    else { throw ClientError("The computer sent an invalid response.") }
    let link = body["status"].string == "approved" ? body["link"].string : nil
    return PairRequest(id: id, secret: secret, code: body["code"].string ?? "", link: link)
  }

  static func decodeStatus(_ data: Data, status: Int) throws -> Status {
    if status == 404 { return .expired }
    let body = try? JSONDecoder().decode(JSONValue.self, from: data)
    guard status == 200, let body else {
      throw ClientError(failureMessage(body, status: status))
    }
    switch body["status"].string {
    case "pending": return .pending
    case "approved":
      guard let link = body["link"].string, !link.isEmpty else {
        throw ClientError("The computer allowed this request but sent no link. Try again.")
      }
      return .approved(link: link)
    case "denied": return .denied
    case "expired": return .expired
    default: throw ClientError("The computer sent an invalid response.")
    }
  }

  static func failureMessage(_ body: JSONValue?, status: Int) -> String {
    if let message = body?["error"].string, !message.isEmpty { return message }
    switch status {
    case 403: return "The computer only takes requests over Tailscale."
    case 429: return "Too many requests are waiting on the computer. Try again in a minute."
    default: return "The computer couldn’t take the request (\(status))."
    }
  }

  // MARK: Transport

  /// The computer could not be reached at all, as opposed to answering with an error.
  struct Unreachable: LocalizedError {
    let message: String
    var errorDescription: String? { message }
  }

  private static func send(_ request: URLRequest, base: URL) async throws -> (Data, Int) {
    var routed = request
    if let url = request.url {
      await TailnetManager.shared.ready(for: url, includeShortNames: true)
      routed.url = TailnetManager.shared.routeHTTPURL(url, includeShortNames: true)
    }
    let session = URLSession(
      configuration: .ephemeral, delegate: PairingHTTPDelegate(), delegateQueue: nil)
    defer { session.invalidateAndCancel() }
    do {
      let (data, response) = try await session.data(for: routed)
      guard let response = response as? HTTPURLResponse else {
        throw ClientError("The computer sent an invalid response.")
      }
      return (data, response.statusCode)
    } catch let error as URLError {
      if error.code == .cancelled || Task.isCancelled { throw CancellationError() }
      let host = base.host ?? "the computer"
      if let url = request.url, routed.url != url,
        let reason = TailnetManager.shared.lastDialError(for: url)
      {
        throw Unreachable(message: "Couldn’t reach \(host) over Tailscale (\(reason)).")
      }
      throw Unreachable(
        message:
          "Couldn’t reach \(host). Check that Tailscale is on for both devices and Zuse is running on the computer."
      )
    }
  }
}
