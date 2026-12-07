import Foundation

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

public struct CloudChat: Codable, Identifiable, Sendable {
  public let workspaceId: String
  public let projectId: String
  public let chatId: String
  public let initialSessionId: String
  public let activeSessionId: String?
  public let title: String
  public let repositoryDisplayName: String
  public let state: String
  public let desiredState: String?
  public let runtimeState: String
  /// The branch the workspace works on, when the server names one.
  public var branch: String? = nil
  /// When the workspace last had activity, in Unix milliseconds.
  public var lastActivityAt: Int? = nil
  /// The repository as the cloud names it (`CloudProject.repositoryIdentity`, like
  /// `github.com/acme/web`), from the projects list; nil when that couldn't load.
  public var repositoryIdentity: String? = nil
  public var id: String { workspaceId + ":" + chatId }
  public var sessionID: String { activeSessionId ?? initialSessionId }
  /// The repository's name for display. Never the raw project id, which older catalogs (and
  /// caches written by older versions) used as a stand-in.
  public var repositoryName: String {
    let name = repositoryDisplayName.trimmingCharacters(in: .whitespacesAndNewlines)
    return name.isEmpty || name == projectId ? Self.unknownRepository : name
  }
  /// When the workspace last had activity, when the server says.
  public var lastActivity: Date? {
    lastActivityAt.map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) }
  }
  /// What a chat's repository is called when the projects list can't name it.
  public static let unknownRepository = "Cloud"
}

public struct CloudClient: Sendable {
  private static let defaultSession = URLSession(
    configuration: .ephemeral, delegate: PairingHTTPDelegate(), delegateQueue: nil)
  let session: URLSession
  public let baseURL: URL
  /// The organization whose workspace cloud requests act in; nil means the personal workspace.
  public let organizationID: String?
  private let token: @Sendable () async throws -> String
  public init(
    baseURL: URL, organizationID: String? = nil, session: URLSession? = nil,
    token: @escaping @Sendable () async throws -> String
  ) {
    self.baseURL = baseURL
    self.organizationID = organizationID.flatMap { $0.isEmpty ? nil : $0 }
    self.session = session ?? Self.defaultSession
    self.token = token
  }
  public func request(
    _ path: String, method: String = "GET", body: JSONValue? = nil, proof: DeviceProof? = nil,
    deviceToken: String? = nil
  ) async throws
    -> JSONValue
  {
    try Task.checkCancellation()
    guard baseURL.scheme == "https", let url = URL(string: path, relativeTo: baseURL)?.absoluteURL,
      url.host == baseURL.host, url.port == baseURL.port, url.user == nil, url.password == nil,
      url.scheme == "https"
    else { throw ClientError("Cloud connections require HTTPS.") }
    var request = URLRequest(url: url)
    request.httpMethod = method
    request.timeoutInterval = 30
    if let deviceToken {
      request.setValue("DPoP \(deviceToken)", forHTTPHeaderField: "Authorization")
    } else {
      request.setValue("Bearer \(try await token())", forHTTPHeaderField: "Authorization")
    }
    // Cloud routes act in the scope header's workspace (personal when absent); personal
    // computer and device routes refuse an organization scope.
    if let organizationID, deviceToken == nil,
      url.path.hasPrefix("/v1/cloud/") || url.path.hasPrefix("/v1/workspace/")
    {
      request.setValue("organization:" + organizationID, forHTTPHeaderField: "x-zuse-workspace")
    }
    if let proof {
      request.setValue(
        try proof.sign(method: method, url: url, accessToken: deviceToken),
        forHTTPHeaderField: "DPoP")
    }
    if let body {
      request.httpBody = try JSONEncoder().encode(body)
      request.setValue("application/json", forHTTPHeaderField: "Content-Type")
    }
    try Task.checkCancellation()
    let started = ContinuousClock.now
    let data: Data
    let response: URLResponse
    do {
      (data, response) = try await session.data(for: request)
    } catch {
      ZuseTrace.log(
        "cloud-http",
        "\(method) \(url.path) failed after \(ZuseTrace.ms(since: started))ms: \(error)")
      throw error
    }
    guard let response = response as? HTTPURLResponse else {
      throw ClientError("Invalid cloud response.")
    }
    ZuseTrace.log(
      "cloud-http",
      "\(method) \(url.path) → \(response.statusCode) \(ZuseTrace.ms(since: started))ms")
    guard (200..<300).contains(response.statusCode) else {
      if response.statusCode == 401 {
        throw ClientError("Your session expired. Sign in again.", code: "authentication-required")
      }
      let detail = try? JSONDecoder().decode(JSONValue.self, from: data)
      let code = detail?["error"].string ?? detail?["code"].string
      let reason =
        detail?["message"].string ?? detail?["error"]["message"].string
        ?? detail?["reason"].string ?? code.map(CloudErrorText.message(for:))
      throw ClientError(
        reason.map { String($0.prefix(500)) } ?? "Cloud request failed (\(response.statusCode)).",
        code: response.statusCode == 403 || response.statusCode == 404 ? "access-unavailable" : code
      )
    }
    if data.isEmpty { return .null }
    return try JSONDecoder().decode(JSONValue.self, from: data)
  }
  /// Asks for the signed-in account and everything in it to be permanently deleted. Returning
  /// means the server accepted; clearing the account's computers carries on there.
  public func deleteAccount() async throws {
    _ = try await request("/v1/account", method: "DELETE")
  }
  public func accountDeletionWorkspaces() async throws -> [AccountDeletionWorkspace] {
    let result = try await request("/v1/account")
    return try JSONDecoder().decode(
      [AccountDeletionWorkspace].self, from: JSONEncoder().encode(result["workspaces"]))
  }
  public func inWorkspace(_ id: String) -> CloudClient {
    CloudClient(baseURL: baseURL, organizationID: id, session: session, token: token)
  }
  /// The account's cloud chats. `/v1/cloud/workspaces` rows only carry a `projectId`, so the
  /// projects list is fetched alongside to name each chat's repository; when that fails the
  /// chats still load, under a generic name rather than the raw id.
  public func chats(scope: CloudChatScope = .active) async throws -> [CloudChat] {
    async let listed = try? projects()
    let rows = try await request("/v1/cloud/workspaces")["workspaces"].array
    return try Self.chats(rows, projects: await listed, scope: scope)
  }
  /// Decodes `/v1/cloud/workspaces` rows into the chats in `scope`, naming each repository from
  /// `projects` (nil when the projects list couldn't be loaded).
  public static func chats(
    _ rows: [JSONValue], projects: [CloudProject]?, scope: CloudChatScope = .active
  ) throws -> [CloudChat] {
    let names = Dictionary(
      (projects ?? []).map { ($0.projectId, $0.displayName) },
      uniquingKeysWith: { first, _ in first })
    let identities = Dictionary(
      (projects ?? []).compactMap { project in
        project.repositoryIdentity.flatMap { $0.isEmpty ? nil : (project.projectId, $0) }
      },
      uniquingKeysWith: { first, _ in first })
    return try rows.filter { row in
      guard !["deleted", "deleting"].contains(row["state"].string ?? "") else { return false }
      let archived =
        ["archived", "archiving"].contains(row["state"].string ?? "")
        || row["desiredState"].string == "archived"
      return scope == .all || (scope == .archived ? archived : !archived)
    }.map { row in
      guard case .object(var value) = row else {
        throw ClientError("Invalid cloud workspace record.")
      }
      let projectID = row["projectId"].string ?? ""
      let repository = [row["repositoryDisplayName"].string, names[projectID]]
        .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
        .first { !$0.isEmpty && $0 != projectID }
      value["title"] = .string(row["title"].string ?? "Cloud chat")
      value["repositoryDisplayName"] = .string(repository ?? CloudChat.unknownRepository)
      value["runtimeState"] = .string(row["runtimeState"].string ?? "unknown")
      value["repositoryIdentity"] = identities[projectID].map(JSONValue.string) ?? .null
      let branch = row["branch"].string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
      value["branch"] = branch.isEmpty ? .null : .string(branch)
      // Unix milliseconds; anything else (an older server's date string) is dropped.
      let activity = row["lastActivityAt"].int ?? row["updatedAt"].int
      value["lastActivityAt"] = activity.map { .number(Double($0)) } ?? .null
      return try JSONValue.object(value).decode(CloudChat.self)
    }
  }
  @discardableResult func prepareConnection(workspaceID: String, wakeIfPaused: Bool = true)
    async throws -> JSONValue
  {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let workspace = try await request("/v1/cloud/workspaces/\(id)")
    if workspace["state"].string == "paused", workspace["desiredState"].string != "ready" {
      guard wakeIfPaused else {
        throw ClientError(
          "This cloud workspace is paused. Open it from Cloud to wake it.", code: "workspace-paused"
        )
      }
      _ = try await control(workspaceID: workspaceID, action: .resume, commandID: UUID().uuidString)
    }
    return workspace
  }
  /// `progress` hears each runtime state while the cloud computer starts, so a caller can tell
  /// a slow wake from a stalled one.
  public func connect(
    workspaceID: String, wakeIfPaused: Bool = true,
    progress: (@Sendable (String) -> Void)? = nil
  ) async throws -> RPCClient {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let workspace = try await waitForRuntime(
      workspaceID: workspaceID,
      prepared: prepareConnection(workspaceID: workspaceID, wakeIfPaused: wakeIfPaused),
      progress: progress)
    let protocolName = try CloudGateway.protocolName(workspace)
    let ticket = try await request(
      "/v1/cloud/workspaces/\(id)/gateway/ticket", method: "POST",
      body: .object([
        "protocol": .string(protocolName),
        "rpcProtocol": .string(
          protocolName == CloudGateway.rust ? CloudGateway.rpc : CloudGateway.effect),
      ]))
    let url = try CloudGateway.validate(
      ticket, workspaceID: workspaceID, protocolName: protocolName, origin: baseURL)
    ZuseTrace.log(
      "cloud",
      "gateway ticket ok → \(ZuseTrace.redact(url.absoluteString)) protocol=\(protocolName)")
    guard let credential = ticket["credential"].string
    else { throw ClientError("Invalid cloud connection ticket.") }
    let rpc = try RPCClient(
      url: url, protocols: [protocolName, credential], cloudExpiresAt: ticket["expiresAt"].int)
    do {
      try await rpc.connect()
      return rpc
    } catch {
      await rpc.close()
      throw error
    }
  }
  /// Waits until the workspace can take a gateway connection, as the desktop app does: ready,
  /// or its runtime ingress already up. Archived, deleted and failed workspaces stop here.
  func waitForRuntime(
    workspaceID: String, prepared: JSONValue, interval: Duration = .seconds(2),
    timeout: Duration = .seconds(600), progress: (@Sendable (String) -> Void)? = nil
  ) async throws -> JSONValue {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let clock = ContinuousClock()
    let deadline = clock.now + timeout
    var workspace = prepared
    var delay = interval
    while true {
      let row =
        workspace["workspace"]["workspaceId"].string == nil ? workspace : workspace["workspace"]
      let state = row["state"].string ?? ""
      progress?(state)
      ZuseTrace.log(
        "cloud",
        "runtime state=\(state) desired=\(row["desiredState"].string ?? "-")"
          + " ingressReady=\(row["runtimeIngressReady"] == .bool(true))")
      if ["archived", "archiving", "deleted", "deleting"].contains(state)
        || ["archived", "deleted"].contains(row["desiredState"].string ?? "")
      {
        throw ClientError(
          "This cloud workspace is archived. Restore it from Cloud to continue.",
          code: "cloud_workspace_unavailable")
      }
      if state == "failed" {
        let status = row["statusCode"].string.map { " (\(CloudErrorText.humanize($0)))" } ?? ""
        throw ClientError(
          "This cloud computer failed to start\(status). Wake it from Cloud to retry.",
          code: "cloud_workspace_unavailable")
      }
      if state == "ready" || row["runtimeIngressReady"] == .bool(true) { return row }
      guard clock.now < deadline else {
        throw ClientError("The cloud computer is still starting. Zuse will keep trying.")
      }
      try await Task.sleep(for: delay)
      delay = min(delay * 2, .seconds(5))
      workspace = try await request("/v1/cloud/workspaces/\(id)")
    }
  }
}

public struct AccountDeletionWorkspace: Codable, Identifiable, Sendable {
  public let id: String
  public let blocksDeletion: Bool
  public let canDeleteWorkspace: Bool
}
