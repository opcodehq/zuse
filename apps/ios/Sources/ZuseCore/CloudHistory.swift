import Foundation

/// A cloud chat's latest messages as the cloud keeps them, readable while its computer sleeps.
public enum CloudHistory {
  public struct Cursor: Sendable, Equatable {
    public let generation: Int
    public let epoch: String
    public let version: Int
  }

  /// Extracts the runtime cursor from either a `"runtime"` or `"not-modified"` reply.
  public static func cursor(_ reply: JSONValue) -> Cursor? {
    let generation = reply["runtimeGeneration"].int ?? reply["head"]["runtimeGeneration"].int
    let epoch = reply["cursor"]["epoch"].string ?? reply["head"]["cursor"]["epoch"].string
    let version = reply["cursor"]["version"].int ?? reply["head"]["cursor"]["version"].int
    guard let generation, let epoch, !epoch.isEmpty, let version else { return nil }
    return Cursor(generation: generation, epoch: epoch, version: version)
  }

  /// The messages in a `task-history` reply; empty when it has none.
  public static func messages(_ reply: JSONValue, sessionID: String) -> [ChatMessage] {
    let transcript = reply["head"]["transcript"]
    guard reply["source"].string == "runtime", !transcript["reset"].array.isEmpty else { return [] }
    var canonical = CanonicalTranscript()
    do { try canonical.apply(.object(["reset": transcript["reset"]])) } catch { return [] }
    return canonical.messages(sessionID: sessionID)
  }
  /// `cached` brought up to date with `latest`: what is older than it, then all of it.
  public static func merge(cached: [ChatMessage], latest: [ChatMessage]) -> [ChatMessage] {
    guard let first = latest.first,
      let start = cached.firstIndex(where: { entry($0) == entry(first) })
    else { return latest.isEmpty ? cached : latest }
    return Array(cached[..<start]) + latest
  }
  private static func entry(_ message: ChatMessage) -> String {
    message.content["_entryId"].string ?? message.id
  }
}

extension CloudClient {
  private static let queryValueAllowed = CharacterSet.alphanumerics.union(
    CharacterSet(charactersIn: "-._~"))

  /// A cloud chat's latest messages. Reading them never wakes its computer.
  public func history(workspaceID: String, sessionID: String) async throws -> [ChatMessage] {
    try await conversation(workspaceID: workspaceID, sessionID: sessionID).messages
  }
  /// A cloud chat as the server keeps it: its latest messages, and what became of those sent.
  public func conversation(workspaceID: String, sessionID: String) async throws -> (
    messages: [ChatMessage], state: CloudConversation
  ) {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let sessionPathID = sessionID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let basePath = "/v1/cloud/workspaces/\(id)/sessions/\(sessionPathID)/task-history"
    let bearer = try await resolvedToken()
    let cacheKey = CloudHistoryCache.Key(
      sessionID: ObjectIdentifier(self.session),
      origin: cacheOriginKey,
      organizationID: organizationID,
      tokenDigest: Self.tokenDigest(bearer),
      workspaceID: workspaceID,
      chatSessionID: sessionID
    )
    let cached = CloudHistoryCache.shared.entry(for: cacheKey)
    let path: String =
      if let cached,
        let encodedEpoch = cached.cursor.epoch.addingPercentEncoding(
          withAllowedCharacters: Self.queryValueAllowed)
      {
        "\(basePath)?knownGeneration=\(cached.cursor.generation)&knownEpoch=\(encodedEpoch)&knownVersion=\(cached.cursor.version)"
      } else {
        basePath
      }
    var reply = try await request(path, precomputedBearer: bearer)
    if reply["source"].string == "not-modified" {
      // An unchanged transcript says nothing of the messages still on their way.
      if let cached { return (cached.messages, CloudConversation(reply)) }
      reply = try await request(basePath, precomputedBearer: bearer)
    }
    let messages = CloudHistory.messages(reply, sessionID: sessionID)
    if reply["source"].string == "runtime", let cursor = CloudHistory.cursor(reply) {
      CloudHistoryCache.shared.store(
        CloudHistoryCache.Entry(cursor: cursor, messages: messages), for: cacheKey)
    } else if reply["source"].string == "object-fallback" || CloudHistory.cursor(reply) == nil {
      CloudHistoryCache.shared.remove(for: cacheKey)
    }
    return (messages, CloudConversation(reply))
  }
}
