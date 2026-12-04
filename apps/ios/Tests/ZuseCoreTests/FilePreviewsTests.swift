import Foundation
import Testing

@testable import ZuseCore

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

private func previewChunk(_ data: Data, offset: Int) -> [String: JSONValue] {
  let end = min(offset + FilePreviews.chunkBytes, data.count)
  return [
    "data": .string(data.subdata(in: offset..<end).base64EncodedString()),
    "size": .number(Double(data.count)), "nextOffset": .number(Double(end)),
    "done": .bool(end == data.count), "checkoutId": .string(""),
    "contentHash": .string(SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()),
  ]
}

@Test func previewChunksReassembleWithPinnedHostIdentity() async throws {
  let bytes = Data(repeating: 97, count: FilePreviews.chunkBytes + 17)
  let expectedHash = previewChunk(bytes, offset: 0)["contentHash"]
  let result = try await FilePreviews.read("/Users/a/Downloads/report.pdf", chatID: "chat") {
    params in
    #expect(params["path"] == .string("/Users/a/Downloads/report.pdf"))
    #expect(params["chatId"] == .string("chat"))
    let offset = params["offset"]!.int!
    if offset > 0 {
      #expect(params["expectedContentHash"] == expectedHash)
      #expect(params["expectedCheckoutId"] == .string(""))
    }
    return .object(previewChunk(bytes, offset: offset))
  }
  #expect(result == bytes)
  let empty = try await FilePreviews.read("empty.txt", chatID: "chat") { _ in
    .object(previewChunk(Data(), offset: 0))
  }
  #expect(empty.isEmpty)
}

@Test func previewChunksRejectInvalidProgressLimitsAndHash() async {
  let bytes = Data(repeating: 97, count: 10)
  let invalid: [[String: JSONValue]] = [
    ["nextOffset": .number(11)], ["nextOffset": .number(10.5)],
    ["done": .bool(false)], ["size": .number(-1)],
    ["size": .number(Double(FilePreviews.maximumBytes + 1))],
    ["data": .string("not base64")], ["data": .string("")],
    ["contentHash": .string(String(repeating: "0", count: 64))],
    ["checkoutId": .null], ["done": .string("true")],
    [
      "data": .string(Data(repeating: 97, count: FilePreviews.chunkBytes + 1).base64EncodedString())
    ],
  ]
  for overrides in invalid {
    await #expect(throws: ClientError.self) {
      _ = try await FilePreviews.read("report.pdf", chatID: "chat") { _ in
        .object(previewChunk(bytes, offset: 0).merging(overrides) { _, new in new })
      }
    }
  }
}

@Test func previewChunksRejectRevisionChangesAndCancellation() async {
  let bytes = Data(repeating: 97, count: FilePreviews.chunkBytes + 17)
  for field in ["contentHash", "checkoutId", "size"] {
    await #expect(throws: ClientError.self) {
      _ = try await FilePreviews.read("report.pdf", chatID: "chat") { params in
        let offset = params["offset"]!.int!
        var response = previewChunk(bytes, offset: offset)
        if offset > 0 {
          response[field] =
            field == "size"
            ? .number(Double(bytes.count + 1))
            : .string(field == "contentHash" ? String(repeating: "0", count: 64) : "changed")
        }
        return .object(response)
      }
    }
  }
  let task = Task {
    try await FilePreviews.read("report.pdf", chatID: "chat") { _ in
      try await Task.sleep(for: .seconds(30))
      return .object(previewChunk(bytes, offset: 0))
    }
  }
  task.cancel()
  await #expect(throws: CancellationError.self) { _ = try await task.value }
}
