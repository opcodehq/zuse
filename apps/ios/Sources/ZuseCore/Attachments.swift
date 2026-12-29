import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

public enum Attachments {
  /// The most a computer that isn't on the current engine takes.
  public static let maximumBytes = 100 * 1024 * 1024
  public static let chunkBytes = 2 * 1024 * 1024
  /// One frame's worth for the current engine. The relay carries frames up to 1 MiB, and this
  /// divides by three, so no chunk but the last ends in padding.
  static let engineChunkBytes = 510_000
  /// Sends a file to a chat's computer. `progress` hears how much of it is there, up to 1.
  public static func upload(
    _ data: Data, name: String, mimeType: String, sessionID: String, rpc: RPCClient,
    progress: @Sendable (Double) async -> Void = { _ in }
  ) async throws -> JSONValue {
    if await rpc.canonical {
      return try await uploadToEngine(
        data, name: name, mimeType: mimeType, rpc: rpc, progress: progress)
    }
    guard data.count <= maximumBytes else {
      throw ClientError("Attachments must be 100 MB or smaller.")
    }
    let base: [String: JSONValue] = [
      "sessionId": .string(sessionID), "mimeType": .string(mimeType), "originalName": .string(name),
    ]
    var result: JSONValue = .null
    if data.count <= chunkBytes {
      var payload = base
      payload["bytes"] = .string(data.base64EncodedString())
      result = try await rpc.call("attachments.upload", payload)
    } else {
      let uploadID = UUID().uuidString
      for offset in stride(from: 0, to: data.count, by: chunkBytes) {
        try Task.checkCancellation()
        let end = min(offset + chunkBytes, data.count)
        var payload = base
        payload["bytes"] = .string(data.subdata(in: offset..<end).base64EncodedString())
        payload["uploadId"] = .string(uploadID)
        payload["offset"] = .number(Double(offset))
        payload["totalBytes"] = .number(Double(data.count))
        result = try await rpc.call("attachments.uploadChunk", payload)
        guard (end == data.count) == (result != .null) else {
          throw ClientError("The upload did not complete. Please attach the file again.")
        }
        await progress(Double(end) / Double(data.count))
      }
    }
    guard let id = result["id"].string, let mime = result["mimeType"].string else {
      throw ClientError("Invalid attachment response.")
    }
    return .object(["id": .string(id), "mimeType": .string(mime), "originalName": .string(name)])
  }
  /// Files of any size, a chunk at a time.
  private static func uploadToEngine(
    _ data: Data, name: String, mimeType: String, rpc: RPCClient,
    progress: @Sendable (Double) async -> Void
  ) async throws -> JSONValue {
    let uploadID = UUID().uuidString
    let size = engineChunkBytes
    do {
      for sequence in 0..<max(1, (data.count + size - 1) / size) {
        try Task.checkCancellation()
        let start = sequence * size
        let end = min(start + size, data.count)
        _ = try await rpc.call(
          "UploadChunk",
          [
            "uploadId": .string(uploadID), "seq": .number(Double(sequence)),
            "data": .string(data.subdata(in: start..<end).base64EncodedString()),
          ], timeout: .seconds(90))
        await progress(Double(end) / Double(max(1, data.count)))
      }
      let result = try await rpc.call(
        "UploadCommit", ["uploadId": .string(uploadID), "fileName": .string(name)],
        timeout: .seconds(150))
      guard let path = result["path"].string else {
        throw ClientError("Missing host attachment path.")
      }
      return .object([
        "id": .string(path), "path": .string(path), "uploadId": .string(uploadID),
        "mimeType": .string(mimeType), "originalName": .string(name),
      ])
    } catch {
      // What engines from before files of any size say.
      guard error.localizedDescription.contains("Upload too large") else { throw error }
      throw ClientError("Update Zuse on the computer to send it files over 32 MB.")
    }
  }
  public static func read(_ id: String, sessionID: String, rpc: RPCClient) async throws -> (
    Data, String, String
  ) {
    if await rpc.canonical {
      var data = Data()
      var metadata: JSONValue = .null
      var offset = 0
      repeat {
        try Task.checkCancellation()
        metadata = try await rpc.call(
          "ReadAttachmentChunk", ["path": .string(id), "offset": .number(Double(offset))])
        guard let encoded = metadata["data"].string, encoded.utf8.count <= 128 * 1024,
          let chunk = Data(base64Encoded: encoded), let next = metadata["nextOffset"].int,
          next == offset + chunk.count, next > offset || metadata["done"].bool
        else { throw ClientError("Invalid attachment chunk.") }
        guard next <= maximumBytes else {
          throw ClientError("This file is too large to open here. It is on the chat’s computer.")
        }
        data.append(chunk)
        offset = next
      } while !metadata["done"].bool
      return (
        data, metadata["mimeType"].string ?? "application/octet-stream",
        metadata["name"].string ?? "Attachment"
      )
    }
    let result = try await rpc.call(
      "attachments.read", ["id": .string(id), "sessionId": .string(sessionID)])
    guard let encoded = result["bytes"].string, encoded.utf8.count <= maximumBytes * 4 / 3 + 8,
      let data = Data(base64Encoded: encoded), data.count <= maximumBytes
    else { throw ClientError("This attachment could not be read.") }
    return (
      data, result["mimeType"].string ?? "application/octet-stream",
      result["originalName"].string ?? "Attachment"
    )
  }

  /// One page of a tool's full output (or `.diff` JSON) that the host keeps beside the transcript.
  public static func toolOutput(_ reference: String, offset: Int = 0, rpc: RPCClient)
    async throws -> ToolOutputPage
  {
    let page = try await rpc.call(
      "FetchToolBlob",
      [
        "blobRef": .string(reference), "offset": .number(Double(offset)),
        "limit": .number(65_536),
      ])
    guard let text = page["text"].string, let next = page["nextOffset"].int,
      let total = page["totalBytes"].int, next >= offset, next <= total
    else { throw ClientError("The host sent an unreadable tool output.") }
    return ToolOutputPage(text: text, next: next, total: total, done: page["done"].bool)
  }

  /// The whole blob (an edit's `.diff` JSON), following pages until the host reports `done`.
  public static func toolBlob(
    _ reference: String, maximumBytes: Int = 8 * 1024 * 1024, rpc: RPCClient
  ) async throws -> String {
    var text = ""
    var offset = 0
    while true {
      let page = try await toolOutput(reference, offset: offset, rpc: rpc)
      text += page.text
      if page.done || page.next >= page.total { return text }
      guard page.next > offset else { throw ClientError("The host stopped sending the change.") }
      guard page.next <= maximumBytes else {
        throw ClientError("This change is too large to show.")
      }
      offset = page.next
    }
  }
}

public struct ToolOutputPage: Equatable, Sendable {
  public let text: String
  public let next: Int
  public let total: Int
  public let done: Bool
  public init(text: String, next: Int, total: Int, done: Bool) {
    self.text = text
    self.next = next
    self.total = total
    self.done = done
  }
}

/// Host-file previews never consult the phone's filesystem or reinterpret an absolute host path.
public enum FilePreviews {
  public static let maximumBytes = 32 * 1024 * 1024
  public static let chunkBytes = 45 * 1024

  public static func read(_ path: String, chatID: String, rpc: RPCClient) async throws -> Data {
    return try await read(path, chatID: chatID) { params in
      do { return try await rpc.call("ReadWorkspaceFileChunk", params) } catch {
        let description = error.localizedDescription.lowercased()
        if description.contains("unknown method") || description.contains("method not found")
          || description.contains("unknownmethod") || description.contains("methodnotfound")
        {
          throw ClientError(
            "Update Zuse on your computer and reconnect to preview files from this chat.",
            code: "previewUpgradeRequired")
        }
        throw error
      }
    }
  }

  /// The same reassembly/validation runs in production and in transport-independent tests.
  static func read(
    _ path: String, chatID: String,
    chunk: @Sendable ([String: JSONValue]) async throws -> JSONValue
  ) async throws -> Data {
    var data = Data()
    var hash: String?
    var checkout: String?
    var size: Int?
    while true {
      try Task.checkCancellation()
      var params: [String: JSONValue] = [
        "chatId": .string(chatID), "path": .string(path), "offset": .number(Double(data.count)),
      ]
      if let hash { params["expectedContentHash"] = .string(hash) }
      if let checkout { params["expectedCheckoutId"] = .string(checkout) }
      let response = try await chunk(params)
      try Task.checkCancellation()
      guard let encoded = response["data"].string,
        encoded.utf8.count <= (chunkBytes + 2) / 3 * 4,
        let bytes = Data(base64Encoded: encoded), bytes.count <= chunkBytes,
        let next = response["nextOffset"].int, response["nextOffset"] == .number(Double(next)),
        next == data.count + bytes.count,
        let total = response["size"].int, response["size"] == .number(Double(total)), total >= 0,
        total <= maximumBytes, next <= total,
        bytes.count == min(chunkBytes, total - data.count),
        let contentHash = response["contentHash"].string, contentHash.count == 64,
        contentHash.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
        let checkoutID = response["checkoutId"].string,
        response["done"] == .bool(next == total),
        next > data.count || next == total,
        hash == nil || hash == contentHash, checkout == nil || checkout == checkoutID,
        size == nil || size == total
      else {
        throw ClientError("The computer sent an invalid or changed file. Reopen the preview.")
      }
      hash = contentHash
      checkout = checkoutID
      size = total
      data.append(bytes)
      if next == total {
        let actual = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        guard actual == contentHash else {
          throw ClientError("The file changed while downloading. Reopen the preview.")
        }
        return data
      }
    }
  }
}
