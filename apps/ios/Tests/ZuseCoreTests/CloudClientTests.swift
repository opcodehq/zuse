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
  private final class Handlers: @unchecked Sendable {
    let lock = NSLock()
    var values: [String: @Sendable (URLRequest) -> (Int, JSONValue)] = [:]
    func set(_ host: String, _ value: (@Sendable (URLRequest) -> (Int, JSONValue))?) {
      lock.lock()
      defer { lock.unlock() }
      values[host] = value
    }
    func get(_ host: String) -> (@Sendable (URLRequest) -> (Int, JSONValue))? {
      lock.lock()
      defer { lock.unlock() }
      return values[host]
    }
  }
  private static let handlers = Handlers()
  static func configure(_ host: String, handler: (@Sendable (URLRequest) -> (Int, JSONValue))?) {
    handlers.set(host, handler)
  }
  override class func canInit(with request: URLRequest) -> Bool { true }
  override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
  override func startLoading() {
    guard let url = request.url, let host = url.host, let handler = Self.handlers.get(host) else {
      client?.urlProtocol(self, didFailWithError: ClientError("No fixture handler"))
      return
    }
    let (status, value) = handler(request)
    let response = HTTPURLResponse(
      url: url, statusCode: status, httpVersion: "HTTP/1.1",
      headerFields: ["Content-Type": "application/json"])!
    client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
    client?.urlProtocol(self, didLoad: (try? JSONEncoder().encode(value)) ?? Data())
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
