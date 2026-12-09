import Foundation

/// A cloud chat's latest messages as the cloud keeps them, readable while its computer sleeps.
public enum CloudHistory {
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
  /// A cloud chat's latest messages. Reading them never wakes its computer.
  public func history(workspaceID: String, sessionID: String) async throws -> [ChatMessage] {
    let id = workspaceID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    let session = sessionID.addingPercentEncoding(withAllowedCharacters: .alphanumerics) ?? ""
    return CloudHistory.messages(
      try await request("/v1/cloud/workspaces/\(id)/sessions/\(session)/task-history"),
      sessionID: sessionID)
  }
}
