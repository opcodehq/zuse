import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

/// Files for a new cloud chat's first message (`crates/protocol/src/cloud_assets.rs`). They upload
/// under the create request's idempotency key before anything is created.
public enum CloudLaunchFiles {
  public static let maximumBytes = 20 * 1024 * 1024
  public static let chunkBytes = 512 * 1024
  /// What servers that don't advertise a limit take per message.
  public static let defaultLimit = 8

  /// The type cloud storage takes for a file, or nil for one it doesn't. Source files and other
  /// text it has no type for go as plain text.
  public static func mimeType(name: String, data: Data) -> String? {
    switch (name as NSString).pathExtension.lowercased() {
    case "png": return "image/png"
    case "jpg", "jpeg": return "image/jpeg"
    case "gif": return "image/gif"
    case "webp": return "image/webp"
    case "avif": return "image/avif"
    case "pdf": return "application/pdf"
    case "md", "markdown": return "text/markdown"
    case "json": return "application/json"
    case "zip": return "application/zip"
    default:
      return !data.contains(0) && String(data: data, encoding: .utf8) != nil ? "text/plain" : nil
    }
  }
  /// Unpadded base64url, as the server reads chunks and digests.
  static func encode(_ data: some DataProtocol) -> String {
    Data(data).base64EncodedString().replacingOccurrences(of: "+", with: "-")
      .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
  }
}

extension CloudClient {
  /// Uploads one file and returns what the create request's `attachments` lists for it.
  /// `uploadID` must stay the same when the upload is tried again.
  public func uploadLaunchFile(
    _ data: Data, name: String, uploadID: String, idempotencyKey: String
  ) async throws -> JSONValue {
    guard !data.isEmpty else { throw ClientError("\(name) is empty.") }
    guard data.count <= CloudLaunchFiles.maximumBytes else {
      throw ClientError("\(name) is too large. Cloud chats take files up to 20 MB.")
    }
    guard let mimeType = CloudLaunchFiles.mimeType(name: name, data: data) else {
      throw ClientError("Cloud chats take images, PDFs, text and zip files. Remove \(name).")
    }
    let identity: [String: JSONValue] = [
      "idempotencyKey": .string(idempotencyKey), "uploadId": .string(uploadID),
    ]
    let size = CloudLaunchFiles.chunkBytes
    for (sequence, start) in stride(from: 0, to: data.count, by: size).enumerated() {
      let chunk = data.subdata(in: start..<min(start + size, data.count))
      try await retryingUpload {
        _ = try await request(
          "/v1/cloud/launch-assets/chunk", method: "POST",
          body: .object(
            identity.merging([
              "seq": .number(Double(sequence)), "bytes": .string(CloudLaunchFiles.encode(chunk)),
            ]) { $1 }))
      }
    }
    var asset = JSONValue.null
    try await retryingUpload {
      asset = try await request(
        "/v1/cloud/launch-assets/commit", method: "POST",
        body: .object(
          identity.merging([
            "mimeType": .string(mimeType), "originalName": .string(name),
            "sizeBytes": .number(Double(data.count)),
            "sha256": .string(CloudLaunchFiles.encode(Data(SHA256.hash(data: data)))),
          ]) { $1 }))["asset"]
    }
    guard asset["assetId"].string != nil else {
      throw ClientError("\(name) couldn’t be uploaded. Try again.")
    }
    return asset
  }
  /// Chunks and commits are idempotent, so a dropped connection is tried again.
  private func retryingUpload(_ send: () async throws -> Void) async throws {
    for attempt in 1... {
      do { return try await send() } catch let error as URLError where attempt < 3 {
        guard error.code != .cancelled else { throw error }
        try await Task.sleep(for: .seconds(attempt))
      }
    }
  }
}
