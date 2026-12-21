import Foundation

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif
#if canImport(ZuseTailnet)
  import ZuseTailnet
#endif

/// Snapshot returned by Zuse's embedded Go `tsnet` node (`StatusJSON`).
public struct TailnetStatus: Codable, Sendable, Equatable {
  public var state: String
  public var authUrl: String?
  public var dnsName: String?
  public var ips: [String]
  public var loginName: String?
  public var tailnetName: String?
  public var proxyAddr: String?
  public var proxyUser: String?
  public var proxyPass: String?
  public var error: String?

  public init(
    state: String = "stopped",
    authUrl: String? = nil,
    dnsName: String? = nil,
    ips: [String] = [],
    loginName: String? = nil,
    tailnetName: String? = nil,
    proxyAddr: String? = nil,
    proxyUser: String? = nil,
    proxyPass: String? = nil,
    error: String? = nil
  ) {
    self.state = state
    self.authUrl = authUrl
    self.dnsName = dnsName
    self.ips = ips
    self.loginName = loginName
    self.tailnetName = tailnetName
    self.proxyAddr = proxyAddr
    self.proxyUser = proxyUser
    self.proxyPass = proxyPass
    self.error = error
  }

  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: CodingKeys.self)
    state = try c.decodeIfPresent(String.self, forKey: .state) ?? "stopped"
    authUrl = try c.decodeIfPresent(String.self, forKey: .authUrl)
    dnsName = try c.decodeIfPresent(String.self, forKey: .dnsName)
    ips = try c.decodeIfPresent([String].self, forKey: .ips) ?? []
    loginName = try c.decodeIfPresent(String.self, forKey: .loginName)
    tailnetName = try c.decodeIfPresent(String.self, forKey: .tailnetName)
    proxyAddr = try c.decodeIfPresent(String.self, forKey: .proxyAddr)
    proxyUser = try c.decodeIfPresent(String.self, forKey: .proxyUser)
    proxyPass = try c.decodeIfPresent(String.self, forKey: .proxyPass)
    error = try c.decodeIfPresent(String.self, forKey: .error)
  }

  public var isRunning: Bool { state == "running" }
  public var needsLogin: Bool { state == "needs_login" }
}

/// Host classification helpers matching `zuse_remote::routes::is_tailnet_host`.
public enum TailnetRouting {
  public static func isTailnetHost(_ rawHost: String) -> Bool {
    let host =
      rawHost
      .trimmingCharacters(in: .whitespacesAndNewlines)
      .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
      .lowercased()
    if host.hasSuffix(".ts.net") { return true }
    let parts = host.split(separator: ".")
    if parts.count == 4 {
      let octets = parts.compactMap { Int($0) }
      if octets.count == 4, octets.allSatisfy({ (0...255).contains($0) }) {
        return octets[0] == 100 && (64...127).contains(octets[1])
      }
    }
    if host.hasPrefix("fd7a:115c:a1e0:") { return true }
    return false
  }
}

#if !os(Linux)
  private final class TailnetProxyAuthDelegate: NSObject, URLSessionDelegate,
    URLSessionTaskDelegate,
    @unchecked Sendable
  {
    private let user: String
    private let pass: String

    init(user: String, pass: String) {
      self.user = user
      self.pass = pass
    }

    func urlSession(
      _ session: URLSession,
      task: URLSessionTask,
      didReceive challenge: URLAuthenticationChallenge
    ) async -> (URLSession.AuthChallengeDisposition, URLCredential?) {
      if challenge.protectionSpace.isProxy(), challenge.previousFailureCount == 0 {
        return (
          .useCredential,
          URLCredential(user: user, password: pass, persistence: .forSession)
        )
      }
      return (.performDefaultHandling, nil)
    }
  }
#endif

/// Manages Zuse's embedded userspace `tsnet` node on iOS and macOS.
/// Runs inside the app process so the standalone Tailscale app is not required
/// and the device's single system VPN slot remains free for any other VPN.
public final class TailnetManager: @unchecked Sendable {
  public static let shared = TailnetManager()

  private static let enabledKey = "zuse.tailnet.enabled"
  private let lock = NSLock()
  private let lifecycleLock = NSLock()
  private var enabledFlag: Bool
  private var stateDir: String?
  private var loginWatcher: Task<Void, Never>?
  #if !os(Linux)
    private var cachedProxyKey: String?
    private var cachedProxySession: URLSession?
  #endif
  #if canImport(ZuseTailnet)
    private var node: ZusetailnetNode?
  #endif

  private init() {
    enabledFlag = UserDefaults.standard.bool(forKey: Self.enabledKey)
  }

  public static var isSupported: Bool {
    #if canImport(ZuseTailnet)
      return true
    #else
      return false
    #endif
  }

  public var enabled: Bool { lock.withLock { enabledFlag } }

  public func setStateDirectory(_ path: String) {
    lock.withLock { stateDir = path }
  }

  /// Restores the embedded Tailscale node on app launch if it was previously enabled.
  public func restoreIfEnabled(stateDirectory: String) {
    setStateDirectory(stateDirectory)
    guard enabled && Self.isSupported else { return }
    Task.detached(priority: .utility) { [self] in
      try? self.start()
    }
  }

  public func start(hostname: String = "", authKey: String = "") throws {
    try lifecycleLock.withLock {
      let dir = lock.withLock { () -> String? in
        enabledFlag = true
        UserDefaults.standard.set(true, forKey: Self.enabledKey)
        return stateDir
      }
      guard let dir else { return }
      #if canImport(ZuseTailnet)
        let current = lock.withLock { () -> ZusetailnetNode in
          if let existing = node { return existing }
          let created = ZusetailnetNewNode()!
          node = created
          return created
        }
        let resolvedHost = hostname.isEmpty ? "zuse-apple" : hostname
        do {
          try current.start(dir, hostname: resolvedHost, authKey: authKey)
        } catch {
          lock.withLock {
            if node === current { node = nil }
            enabledFlag = false
            UserDefaults.standard.set(false, forKey: Self.enabledKey)
          }
          try? current.stop()
          throw error
        }
        startLoginWatcherLocked()
      #else
        _ = (dir, hostname, authKey)
        lock.withLock {
          enabledFlag = false
          UserDefaults.standard.set(false, forKey: Self.enabledKey)
        }
        throw ClientError(
          "Built-in Tailscale (ZuseTailnet.xcframework) is not linked in this build. Run apps/ios/scripts/build-tailnet-apple.py on macOS."
        )
      #endif
    }
    PairedNetwork.changed()
  }

  public func stop() {
    lifecycleLock.withLock {
      lock.withLock {
        enabledFlag = false
        UserDefaults.standard.set(false, forKey: Self.enabledKey)
      }
      stopNodeOnlyLocked()
    }
    PairedNetwork.changed()
  }

  public func logout() throws {
    var logoutError: Error?
    lifecycleLock.withLock {
      cancelLoginWatcherLocked()
      invalidateProxySessionLocked()
      let dir = lock.withLock { () -> String? in
        enabledFlag = false
        UserDefaults.standard.set(false, forKey: Self.enabledKey)
        return stateDir
      }
      #if canImport(ZuseTailnet)
        let existing = lock.withLock { () -> ZusetailnetNode? in
          let n = node
          node = nil
          return n
        }
        if let existing {
          do {
            try existing.logout()
          } catch {
            logoutError = error
          }
        }
      #endif
      // Always remove local keys even when offline so re-enabling starts fresh.
      if let dir {
        try? FileManager.default.removeItem(atPath: dir)
      }
    }
    PairedNetwork.changed()
    if let logoutError { throw logoutError }
  }

  public func status() -> TailnetStatus {
    #if canImport(ZuseTailnet)
      let existing = lock.withLock { node }
      guard let existing else { return TailnetStatus() }
      let raw = existing.statusJSON()
      guard let data = raw.data(using: .utf8),
        let parsed = try? JSONDecoder().decode(TailnetStatus.self, from: data)
      else {
        return TailnetStatus()
      }
      return parsed
    #else
      return TailnetStatus()
    #endif
  }

  /// Notifies the embedded `tsnet` node that the device's network changed
  /// (e.g. Wi-Fi ↔ cellular) or the app returned from background so it rebinds
  /// sockets promptly instead of waiting out stale connections.
  public func networkChanged() {
    #if canImport(ZuseTailnet)
      guard lock.withLock({ enabledFlag }), let existing = lock.withLock({ node }) else { return }
      Task.detached(priority: .utility) {
        existing.networkChanged()
      }
    #endif
  }

  /// Most recent error returned by `tsnet.Server.Dial` on a loopback forwarder, if any.
  public func lastDialError() -> String? {
    #if canImport(ZuseTailnet)
      guard let existing = lock.withLock({ node }) else { return nil }
      let err = existing.lastDialError().trimmingCharacters(in: .whitespacesAndNewlines)
      return err.isEmpty ? nil : err
    #else
      return nil
    #endif
  }

  /// Resolves the URL and `URLSession` to use for a WebSocket dial:
  /// - `ws://` tailnet URLs rewrite to a loopback TCP forwarder backed by `tsnet.Dial`.
  /// - `wss://` tailnet URLs keep the original hostname (preserving TLS SNI) and use a
  ///   `URLSession` configured with `tsnet`'s authenticated loopback HTTP CONNECT proxy.
  public func webSocketSession(for url: URL, fallback: URLSession) -> (URL, URLSession) {
    guard let host = url.host, TailnetRouting.isTailnetHost(host) else { return (url, fallback) }
    let active = lock.withLock { enabledFlag }
    let st = status()
    guard active && st.isRunning else { return (url, fallback) }

    if url.scheme == "ws" {
      return (routeWebSocketURL(url), fallback)
    }

    #if !os(Linux)
      if url.scheme == "wss",
        let proxyAddr = st.proxyAddr, !proxyAddr.isEmpty,
        let proxyUser = st.proxyUser, !proxyUser.isEmpty,
        let proxyPass = st.proxyPass, !proxyPass.isEmpty,
        let colon = proxyAddr.lastIndex(of: ":"),
        let proxyPort = Int(proxyAddr[proxyAddr.index(after: colon)...]),
        (1...65535).contains(proxyPort)
      {
        let proxyHost = String(proxyAddr[..<colon])
          .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        let session = proxiedURLSession(
          host: proxyHost, port: proxyPort, user: proxyUser, pass: proxyPass)
        return (url, session)
      }
    #endif

    return (url, fallback)
  }

  /// Rewrites a `ws://` or `http://` tailnet URL to a local loopback TCP
  /// forwarder backed by `tsnet.Server.Dial` when the embedded node is running,
  /// allowing `URLSession` to reach the tailnet without claiming iOS's system
  /// VPN slot.
  public func routeWebSocketURL(_ url: URL) -> URL {
    routeLoopbackURL(url, allowedSchemes: ["ws"])
  }

  /// Rewrites an `http://` tailnet URL to a local loopback TCP forwarder backed
  /// by `tsnet.Server.Dial` when the embedded node is running.
  /// Rewrites a tailnet `http://` URL (including MagicDNS short names when
  /// `includeShortNames` is true) to a loopback forwarder port backed by the
  /// embedded `tsnet` node.
  public func routeHTTPURL(_ url: URL, includeShortNames: Bool = false) -> URL {
    routeLoopbackURL(url, allowedSchemes: ["http"], includeShortNames: includeShortNames)
  }

  private func routeLoopbackURL(
    _ url: URL, allowedSchemes: Set<String>, includeShortNames: Bool = false
  ) -> URL {
    guard let host = url.host else { return url }
    let isShortName = includeShortNames && !host.contains(".") && !host.contains(":")
    guard TailnetRouting.isTailnetHost(host) || isShortName else { return url }
    guard let scheme = url.scheme?.lowercased(), allowedSchemes.contains(scheme) else { return url }
    let active = lock.withLock { enabledFlag }
    guard active && status().isRunning else { return url }

    #if canImport(ZuseTailnet)
      guard let existing = lock.withLock({ node }) else { return url }
      let port = url.port ?? 80
      let target = host.contains(":") ? "[\(host)]:\(port)" : "\(host):\(port)"
      var localPort = 0
      do {
        try existing.forward(target, ret0_: &localPort)
      } catch {
        return url
      }
      guard localPort > 0 else { return url }
      var components = URLComponents(url: url, resolvingAgainstBaseURL: false)
      components?.host = "127.0.0.1"
      components?.port = localPort
      return components?.url ?? url
    #else
      return url
    #endif
  }

  #if !os(Linux)
    private func proxiedURLSession(
      host: String, port: Int, user: String, pass: String
    ) -> URLSession {
      let key = "\(host):\(port):\(user)"
      return lock.withLock {
        if cachedProxyKey == key, let existing = cachedProxySession {
          return existing
        }
        cachedProxySession?.invalidateAndCancel()
        let config = URLSessionConfiguration.ephemeral
        config.connectionProxyDictionary = [
          "HTTPSEnable": 1,
          "HTTPSProxy": host,
          "HTTPSPort": port,
          "HTTPEnable": 1,
          "HTTPProxy": host,
          "HTTPPort": port,
        ]
        let delegate = TailnetProxyAuthDelegate(user: user, pass: pass)
        let session = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
        cachedProxyKey = key
        cachedProxySession = session
        return session
      }
    }
  #endif

  private func invalidateProxySessionLocked() {
    #if !os(Linux)
      lock.withLock {
        cachedProxySession?.invalidateAndCancel()
        cachedProxySession = nil
        cachedProxyKey = nil
      }
    #endif
  }

  private func startLoginWatcherLocked() {
    cancelLoginWatcherLocked()
    let task = Task.detached(priority: .utility) { [weak self] in
      while !Task.isCancelled {
        guard let self else { return }
        if !self.enabled { return }
        if self.status().isRunning {
          PairedNetwork.changed()
          return
        }
        try? await Task.sleep(for: .milliseconds(1500))
      }
    }
    lock.withLock { loginWatcher = task }
  }

  private func cancelLoginWatcherLocked() {
    let existing = lock.withLock { () -> Task<Void, Never>? in
      let t = loginWatcher
      loginWatcher = nil
      return t
    }
    existing?.cancel()
  }

  private func stopNodeOnlyLocked() {
    cancelLoginWatcherLocked()
    invalidateProxySessionLocked()
    #if canImport(ZuseTailnet)
      let existing = lock.withLock { () -> ZusetailnetNode? in
        let n = node
        node = nil
        return n
      }
      try? existing?.stop()
    #endif
  }
}
