import Foundation
import Testing

@testable import ZuseCore

#if canImport(FoundationNetworking)
  import FoundationNetworking
#endif

private final class RequestProbe: @unchecked Sendable {
  let lock = NSLock()
  private var requests: [URLRequest] = []
  func record(_ request: URLRequest) {
    lock.lock()
    defer { lock.unlock() }
    requests.append(request)
  }
  func snapshot() -> [URLRequest] {
    lock.lock()
    defer { lock.unlock() }
    return requests
  }
}
private final class MockHTTP: URLProtocol, @unchecked Sendable {
  typealias ResponseHandler = @Sendable (URLRequest) -> (Int, [String: String], Data?)
  private final class Handlers: @unchecked Sendable {
    let lock = NSLock()
    var values: [String: ResponseHandler] = [:]
    func set(_ host: String, _ value: ResponseHandler?) {
      lock.lock()
      defer { lock.unlock() }
      values[host] = value
    }
    func get(_ host: String) -> ResponseHandler? {
      lock.lock()
      defer { lock.unlock() }
      return values[host]
    }
  }
  private static let handlers = Handlers()
  static func configure(_ host: String, handler: (@Sendable (URLRequest) -> (Int, JSONValue))?) {
    if let handler {
      handlers.set(host) { request in
        let (status, value) = handler(request)
        return (status, ["Content-Type": "application/json"], try? JSONEncoder().encode(value))
      }
    } else {
      handlers.set(host, nil)
    }
  }
  static func configureWithHeaders(_ host: String, handler: ResponseHandler?) {
    handlers.set(host, handler)
  }
  override class func canInit(with request: URLRequest) -> Bool { true }
  override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
  override func startLoading() {
    guard let url = request.url, let host = url.host, let handler = Self.handlers.get(host) else {
      client?.urlProtocol(self, didFailWithError: ClientError("No fixture handler"))
      return
    }
    let (status, headers, payload) = handler(request)
    var mergedHeaders = headers
    if mergedHeaders["Content-Type"] == nil, payload != nil {
      mergedHeaders["Content-Type"] = "application/json"
    }
    let response = HTTPURLResponse(
      url: url, statusCode: status, httpVersion: "HTTP/1.1",
      headerFields: mergedHeaders)!
    client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
    if let payload {
      client?.urlProtocol(self, didLoad: payload)
    }
    client?.urlProtocolDidFinishLoading(self)
  }
  override func stopLoading() {}
}
private func fixture(
  organization: String? = nil, _ handler: @escaping @Sendable (URLRequest) -> (Int, JSONValue)
) -> (CloudClient, URLSession, String) {
  let host = UUID().uuidString.lowercased() + ".test"
  MockHTTP.configure(host, handler: handler)
  let configuration = URLSessionConfiguration.ephemeral
  configuration.protocolClasses = [MockHTTP.self]
  let session = URLSession(configuration: configuration)
  return (
    CloudClient(
      baseURL: URL(string: "https://" + host)!, organizationID: organization, session: session
    ) { "access-token" },
    session, host
  )
}
private func fixtureWithHeaders(
  organization: String? = nil,
  token: @escaping @Sendable () async throws -> String = { "access-token" },
  _ handler: @escaping MockHTTP.ResponseHandler
) -> (CloudClient, URLSession, String) {
  let host = UUID().uuidString.lowercased() + ".test"
  MockHTTP.configureWithHeaders(host, handler: handler)
  let configuration = URLSessionConfiguration.ephemeral
  configuration.protocolClasses = [MockHTTP.self]
  let session = URLSession(configuration: configuration)
  return (
    CloudClient(
      baseURL: URL(string: "https://" + host)!, organizationID: organization, session: session,
      token: token
    ),
    session, host
  )
}
private func body(_ request: URLRequest) throws -> JSONValue {
  var bytes = request.httpBody
  if bytes == nil, let stream = request.httpBodyStream {
    stream.open()
    defer { stream.close() }
    var data = Data()
    var buffer = [UInt8](repeating: 0, count: 4096)
    while true {
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count <= 0 { break }
      data.append(contentsOf: buffer.prefix(count))
    }
    bytes = data
  }
  return try JSONDecoder().decode(JSONValue.self, from: #require(bytes))
}

@Test func cloudProofBindsTheDeviceAuthorizationToken() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .object([:]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  let proof = try DeviceProof(rawKey: DeviceProof.generateKey())
  _ = try await client.request(
    "/v1/environments/host/connect", method: "POST", proof: proof, deviceToken: "device-access")
  let request = try #require(probe.snapshot().first)
  #expect(request.value(forHTTPHeaderField: "Authorization") == "DPoP device-access")
  let actual = try #require(request.value(forHTTPHeaderField: "DPoP"))
  let expected = try proof.sign(method: "POST", url: request.url!, accessToken: "device-access")
  func claims(_ jwt: String) throws -> JSONValue {
    var encoded = String(jwt.split(separator: ".")[1]).replacingOccurrences(of: "-", with: "+")
      .replacingOccurrences(of: "_", with: "/")
    encoded += String(repeating: "=", count: (4 - encoded.count % 4) % 4)
    return try JSONDecoder().decode(JSONValue.self, from: #require(Data(base64Encoded: encoded)))
  }
  #expect(try claims(actual)["ath"] == claims(expected)["ath"])
  #expect(try claims(actual)["ath"].string != nil)
}

@Test func cloudConnectionWakesPausedWorkspaceWithoutReplacingIt() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (
      200,
      request.httpMethod == "POST"
        ? .object(["workspaceId": .string("workspace/one")]) : .object(["state": .string("paused")])
    )
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  try await client.prepareConnection(workspaceID: "workspace/one")
  let requests = probe.snapshot()
  #expect(requests.count == 2)
  #expect(requests[0].httpMethod == "GET")
  #expect(requests[1].url?.absoluteString.contains("workspace%2Fone/resume") == true)
  #expect(requests[1].httpMethod == "POST")
  #expect(
    requests.allSatisfy { $0.value(forHTTPHeaderField: "Authorization") == "Bearer access-token" })
}

@Test func cloudReadDoesNotResumeAnAlreadyReadyWorkspace() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .object(["state": .string("ready")]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  try await client.prepareConnection(workspaceID: "workspace")
  #expect(probe.snapshot().count == 1)
}

@Test func cloudCredentialsCannotBeSentToAnotherOrigin() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .null)
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  await #expect(throws: ClientError.self) {
    _ = try await client.request("https://other.test/v1/cloud/projects")
  }
  await #expect(throws: ClientError.self) {
    _ = try await client.request("http://" + host + "/v1/cloud/projects")
  }
  #expect(probe.snapshot().isEmpty)
}

@Test func reconnectDoesNotUndoAPausedWorkspace() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .object(["state": .string("paused"), "desiredState": .string("paused")]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  do {
    try await client.prepareConnection(workspaceID: "workspace", wakeIfPaused: false)
    Issue.record("Automatic reconnection must respect pause")
  } catch let error as ClientError {
    #expect(error.code == "workspace-paused")
    #expect(error.requiresUserAction)
  }
  #expect(probe.snapshot().map(\.httpMethod) == ["GET"])
}

@Test func cloudLifecycleRequestsKeepTheirOriginalIdentityAndResource() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .object(["workspaceId": .string("workspace/one")]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  for action in CloudWorkspaceAction.allCases {
    _ = try await client.control(
      workspaceID: "workspace/one", action: action, commandID: "original-" + action.rawValue)
  }
  let requests = probe.snapshot()
  #expect(requests.count == 4)
  for (request, action) in zip(requests, CloudWorkspaceAction.allCases) {
    #expect(request.httpMethod == "POST")
    #expect(request.url?.absoluteString.contains("workspace%2Fone/" + action.rawValue) == true)
    var bytes = request.httpBody
    if bytes == nil, let stream = request.httpBodyStream {
      stream.open()
      defer { stream.close() }
      var buffer = [UInt8](repeating: 0, count: 4096)
      let count = stream.read(&buffer, maxLength: buffer.count)
      if count > 0 { bytes = Data(buffer.prefix(count)) }
    }
    let body = try JSONDecoder().decode(JSONValue.self, from: #require(bytes))
    #expect(body["workspaceId"].string == "workspace/one")
    #expect(body["commandId"].string == "original-" + action.rawValue)
  }
}

@Test func retiredAccountCredentialsPreventTheRequestFromBeingSent() async throws {
  let probe = RequestProbe()
  let (base, session, host) = fixture { request in
    probe.record(request)
    return (200, .null)
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  let retired = CloudClient(baseURL: base.baseURL, session: session) { throw CancellationError() }
  await #expect(throws: CancellationError.self) {
    _ = try await retired.request(
      "/v1/cloud/agents/configure", method: "POST",
      body: .object(["secret": .string("private-key")]))
  }
  #expect(probe.snapshot().isEmpty)
}

@Test func removingAComputerFromTheAccountNamesItAndSurfacesRefusals() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture(organization: "org_team") { request in
    probe.record(request)
    return probe.snapshot().count == 1
      ? (200, .object(["ok": .bool(true)]))
      : (503, .object(["error": .string("managed_tunnel_disabled")]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  try await client.unlinkEnvironment("studio")
  let request = try #require(probe.snapshot().first)
  #expect(request.httpMethod == "POST")
  #expect(request.url?.path == "/v1/client/environment-unlink")
  // Personal computers refuse an organization scope.
  #expect(request.value(forHTTPHeaderField: "x-zuse-workspace") == nil)
  await #expect(throws: ClientError.self) { try await client.unlinkEnvironment("studio") }
}

@Test func organizationScopeIsSentOnlyToCloudRoutes() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture(organization: "org_team") { request in
    probe.record(request)
    return (200, .object(["workspaces": .array([]), "environments": .array([])]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  _ = try await client.chats()
  _ = try await client.environments()
  let requests = probe.snapshot()
  func scope(_ path: String) -> String? {
    requests.first { $0.url?.path == path }?.value(forHTTPHeaderField: "x-zuse-workspace")
  }
  #expect(scope("/v1/cloud/workspaces") == "organization:org_team")
  #expect(scope("/v1/cloud/projects") == "organization:org_team")
  // Personal computers refuse an organization scope (`environment_scope_not_supported`).
  #expect(requests.contains { $0.url?.path == "/v1/environments" })
  #expect(scope("/v1/environments") == nil)
  let (personal, personalSession, personalHost) = fixture { request in
    probe.record(request)
    return (200, .object(["workspaces": .array([])]))
  }
  defer {
    personalSession.invalidateAndCancel()
    MockHTTP.configure(personalHost, handler: nil)
  }
  _ = try await personal.chats()
  #expect(probe.snapshot().last?.value(forHTTPHeaderField: "x-zuse-workspace") == nil)
}

private final class Counter: @unchecked Sendable {
  private let lock = NSLock()
  private var value = 0
  func next() -> Int {
    lock.lock()
    defer { lock.unlock() }
    value += 1
    return value - 1
  }
}

@Test func launchFilesUploadInChunksUnderTheCreateKey() async throws {
  let probe = RequestProbe()
  let (client, session, host) = fixture { request in
    probe.record(request)
    return (200, .object(["asset": .object(["assetId": .string("asset_1")])]))
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configure(host, handler: nil)
  }
  let data = Data(repeating: 7, count: CloudLaunchFiles.chunkBytes + 5)
  let asset = try await client.uploadLaunchFile(
    data, name: "shot.png", uploadID: "file", idempotencyKey: "launch")
  #expect(asset["assetId"].string == "asset_1")
  let requests = probe.snapshot()
  #expect(
    requests.map(\.url?.lastPathComponent) == ["chunk", "chunk", "commit"]
      && requests.allSatisfy { $0.httpMethod == "POST" })
  let bodies = try requests.map(body)
  #expect(
    bodies.allSatisfy {
      $0["idempotencyKey"].string == "launch" && $0["uploadId"].string == "file"
    })
  #expect(bodies[1]["seq"].int == 1 && bodies[1]["bytes"].string == "BwcHBwc")
  #expect(bodies[2]["sizeBytes"].int == data.count)
  #expect(bodies[2]["mimeType"].string == "image/png")
  #expect(bodies[2]["sha256"].string?.count == 43)
}

@Test func cloudClientReusesETagAndAvoidsBodyTransferOn304() async throws {
  let probe = RequestProbe()
  func workspace(_ idx: Int) -> JSONValue {
    let ready = idx == 0
    let updatedAt: Double = 1_796_832_000_000 + Double(idx) * 1000
    var row: [String: JSONValue] = [:]
    row["workspaceId"] = .string("ws-\(idx)")
    row["projectId"] = .string("proj-\(idx % 3)")
    row["chatId"] = .string("chat-\(idx)")
    row["initialSessionId"] = .string("sess-\(idx)")
    row["activeSessionId"] = .string("sess-\(idx)")
    row["title"] = .string("Refactor workspace pipeline part \(idx)")
    row["repositoryDisplayName"] = .string("opcodehq/zuse")
    row["state"] = .string(ready ? "ready" : "paused")
    row["desiredState"] = .string(ready ? "ready" : "paused")
    row["runtimeState"] = .string(ready ? "ready" : "sleeping")
    row["branch"] = .string("feature/workspace-\(idx)")
    row["updatedAt"] = .number(updatedAt)
    return .object(row)
  }
  let workspaces: [JSONValue] = (0..<12).map(workspace)
  let payload = try JSONEncoder().encode(JSONValue.object(["workspaces": .array(workspaces)]))
  let (client, session, host) = fixtureWithHeaders { request in
    probe.record(request)
    if request.value(forHTTPHeaderField: "If-None-Match") == "W/\"w-v1\"" {
      return (304, ["ETag": "W/\"w-v1\"", "Cache-Control": "no-store"], nil)
    }
    return (200, ["ETag": "W/\"w-v1\"", "Cache-Control": "no-store"], payload)
  }
  defer {
    session.invalidateAndCancel()
    MockHTTP.configureWithHeaders(host, handler: nil)
  }

  let first = try await client.request("/v1/cloud/workspaces")
  let second = try await client.request("/v1/cloud/workspaces")
  #expect(first == second)
  #expect(second["workspaces"].array.count == 12)

  let requests = probe.snapshot()
  #expect(requests.count == 2)
  #expect(requests[0].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[1].value(forHTTPHeaderField: "If-None-Match") == "W/\"w-v1\"")
}

@Test func cloudClientETagCacheIsolatesOrganizationsAndTokens() async throws {
  let probe = RequestProbe()
  let counter = Counter()
  let host = UUID().uuidString.lowercased() + ".test"
  MockHTTP.configureWithHeaders(host) { request in
    probe.record(request)
    let org = request.value(forHTTPHeaderField: "x-zuse-workspace") ?? "personal"
    let auth = request.value(forHTTPHeaderField: "Authorization") ?? ""
    let tag = "\"\(org):\(auth)\""
    if request.value(forHTTPHeaderField: "If-None-Match") == tag {
      return (304, ["ETag": tag], nil)
    }
    let n = counter.next()
    let body = try? JSONEncoder().encode(
      JSONValue.object(["scope": .string(org), "seq": .number(Double(n))]))
    return (200, ["ETag": tag], body)
  }
  let config = URLSessionConfiguration.ephemeral
  config.protocolClasses = [MockHTTP.self]
  let session = URLSession(configuration: config)
  defer {
    session.invalidateAndCancel()
    MockHTTP.configureWithHeaders(host, handler: nil)
  }
  let baseURL = URL(string: "https://" + host)!
  let personalA = CloudClient(baseURL: baseURL, organizationID: nil, session: session) { "token-a" }
  let orgClient = CloudClient(baseURL: baseURL, organizationID: "org_1", session: session) {
    "token-a"
  }
  let personalB = CloudClient(baseURL: baseURL, organizationID: nil, session: session) { "token-b" }

  let p1 = try await personalA.request("/v1/cloud/workspaces")
  let o1 = try await orgClient.request("/v1/cloud/workspaces")
  let b1 = try await personalB.request("/v1/cloud/workspaces")
  let p2 = try await personalA.request("/v1/cloud/workspaces")
  #expect(p1["seq"].int == 0)
  #expect(o1["seq"].int == 1)
  #expect(b1["seq"].int == 2)
  #expect(p2 == p1)

  let requests = probe.snapshot()
  #expect(requests.count == 4)
  #expect(requests[0].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[1].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[2].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[3].value(forHTTPHeaderField: "If-None-Match") == "\"personal:Bearer token-a\"")
}

@Test func cloudClientMutationUntaggedAndAuthFailureRespectCacheSafety() async throws {
  let probe = RequestProbe()
  let host = UUID().uuidString.lowercased() + ".test"
  let counter = Counter()
  MockHTTP.configureWithHeaders(host) { request in
    probe.record(request)
    if request.httpMethod == "POST" {
      let body = try? JSONEncoder().encode(JSONValue.object(["ok": .bool(true)]))
      return (200, [:], body)
    }
    if request.url?.path == "/v1/cloud/untagged" {
      let n = counter.next()
      let body = try? JSONEncoder().encode(JSONValue.object(["n": .number(Double(n))]))
      return (200, ["Cache-Control": "no-store"], body)
    }
    if request.url?.path == "/v1/cloud/workspaces",
      request.value(forHTTPHeaderField: "Authorization") == "Bearer expired"
    {
      let body = try? JSONEncoder().encode(JSONValue.object(["error": .string("unauthorized")]))
      return (401, [:], body)
    }
    let n = counter.next()
    let body = try? JSONEncoder().encode(JSONValue.object(["n": .number(Double(n))]))
    return (200, ["ETag": "\"v-\(n)\""], body)
  }
  let config = URLSessionConfiguration.ephemeral
  config.protocolClasses = [MockHTTP.self]
  let session = URLSession(configuration: config)
  defer {
    session.invalidateAndCancel()
    MockHTTP.configureWithHeaders(host, handler: nil)
  }
  let baseURL = URL(string: "https://" + host)!
  final class TokenBox: @unchecked Sendable {
    var value = "good"
  }
  let box = TokenBox()
  let client = CloudClient(baseURL: baseURL, session: session) { box.value }

  // 1) POST invalidates previously cached GETs for this scope.
  _ = try await client.request("/v1/cloud/projects")
  _ = try await client.request("/v1/cloud/projects", method: "POST", body: .object([:]))
  _ = try await client.request("/v1/cloud/projects")

  // 2) A response without an ETag is never cached.
  _ = try await client.request("/v1/cloud/untagged")
  _ = try await client.request("/v1/cloud/untagged")

  // 3) 401 invalidates cached GETs for this scope.
  _ = try await client.request("/v1/cloud/workspaces")
  box.value = "expired"
  await #expect(throws: ClientError.self) {
    _ = try await client.request("/v1/cloud/workspaces")
  }
  box.value = "good"
  _ = try await client.request("/v1/cloud/workspaces")

  let requests = probe.snapshot()
  #expect(requests.count == 8)
  #expect(requests[0].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[2].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[3].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[4].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[5].value(forHTTPHeaderField: "If-None-Match") == nil)
  #expect(requests[7].value(forHTTPHeaderField: "If-None-Match") == nil)
}

@Test func cloudClientHistoryCachesCursorAndRevalidatesWithNotModified() async throws {
  let probe = RequestProbe()
  let host = UUID().uuidString.lowercased() + ".test"
  let counter = Counter()
  let entries: [JSONValue] = (0..<25).map { idx in
    .object([
      "id": .string("msg-\(idx)"),
      "role": .string(idx % 2 == 0 ? "user" : "assistant"),
      "createdAt": .number(1_796_832_000_000 + Double(idx) * 1000),
      "parts": .array([
        .object([
          "id": .string("t-\(idx)"),
          "kind": .string("text"),
          "text": .string(
            "Completed workspace verification pass \(idx) with cached head metadata."),
        ])
      ]),
    ])
  }
  let runtimeReply: JSONValue = .object([
    "source": .string("runtime"),
    "head": .object([
      "runtimeGeneration": .number(3),
      "cursor": .object(["epoch": .string("ep-1"), "version": .number(42)]),
      "transcript": .object(["reset": .array(entries)]),
    ]),
  ])
  let notModifiedReply: JSONValue = .object([
    "source": .string("not-modified"),
    "sessionId": .string("sess-1"),
    "runtimeGeneration": .number(3),
    "cursor": .object(["epoch": .string("ep-1"), "version": .number(42)]),
  ])
  let fullBytes = try JSONEncoder().encode(runtimeReply)
  let revalidatedBytes = try JSONEncoder().encode(notModifiedReply)

  MockHTTP.configureWithHeaders(host) { request in
    probe.record(request)
    if request.httpMethod == "POST" {
      return (200, [:], try? JSONEncoder().encode(JSONValue.object(["ok": .bool(true)])))
    }
    if request.value(forHTTPHeaderField: "Authorization") == "Bearer expired" {
      return (
        401, [:], try? JSONEncoder().encode(JSONValue.object(["error": .string("unauthorized")]))
      )
    }
    let query = URLComponents(url: request.url!, resolvingAgainstBaseURL: false)?.queryItems ?? []
    let gen = query.first { $0.name == "knownGeneration" }?.value
    let epoch = query.first { $0.name == "knownEpoch" }?.value
    let version = query.first { $0.name == "knownVersion" }?.value
    if gen == "3", epoch == "ep-1", version == "42" {
      return (200, [:], revalidatedBytes)
    }
    _ = counter.next()
    return (200, [:], fullBytes)
  }

  let config = URLSessionConfiguration.ephemeral
  config.protocolClasses = [MockHTTP.self]
  let session = URLSession(configuration: config)
  defer {
    session.invalidateAndCancel()
    MockHTTP.configureWithHeaders(host, handler: nil)
  }
  let baseURL = URL(string: "https://" + host)!
  final class TokenBox: @unchecked Sendable { var value = "good" }
  let box = TokenBox()
  let personal = CloudClient(baseURL: baseURL, organizationID: nil, session: session) { box.value }
  let orgClient = CloudClient(baseURL: baseURL, organizationID: "org_1", session: session) {
    box.value
  }

  let first = try await personal.history(workspaceID: "ws-1", sessionID: "sess-1")
  let second = try await personal.history(workspaceID: "ws-1", sessionID: "sess-1")
  let orgFirst = try await orgClient.history(workspaceID: "ws-1", sessionID: "sess-1")
  #expect(first.count == 25)
  #expect(second == first)
  #expect(orgFirst == first)

  // Non-GET mutation and 401 each clear the cached cursor for personal scope.
  _ = try await personal.request(
    "/v1/cloud/workspaces/ws-1/rename", method: "POST", body: .object([:]))
  _ = try await personal.history(workspaceID: "ws-1", sessionID: "sess-1")
  box.value = "expired"
  await #expect(throws: ClientError.self) {
    _ = try await personal.history(workspaceID: "ws-1", sessionID: "sess-1")
  }
  box.value = "good"
  _ = try await personal.history(workspaceID: "ws-1", sessionID: "sess-1")

  let requests = probe.snapshot()
  #expect(requests.count == 7)
  #expect(requests[0].url?.query == nil)
  #expect(requests[1].url?.query?.contains("knownGeneration=3") == true)
  #expect(requests[1].url?.query?.contains("knownEpoch=ep-1") == true)
  #expect(requests[1].url?.query?.contains("knownVersion=42") == true)
  #expect(requests[2].url?.query == nil)
  #expect(requests[4].url?.query == nil)
  #expect(requests[6].url?.query == nil)

  let saved = 100.0 * (1.0 - Double(revalidatedBytes.count) / Double(fullBytes.count))
  print(
    "MEASURED_PR15_IOS_HISTORY_REVALIDATE full=\(fullBytes.count) revalidated=\(revalidatedBytes.count) saved=\(String(format: "%.1f", saved))%"
  )
  #expect(revalidatedBytes.count * 5 < fullBytes.count)
}
