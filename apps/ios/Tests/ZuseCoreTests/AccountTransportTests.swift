import Foundation
import Testing

@testable import ZuseCore

#if canImport(zlib)
  import zlib
#endif

private actor AccountFixture {
  let origin = "https://host.example"
  let wrongIdentity: Bool
  let renews: Bool
  var issued = 0
  var authentications = 0
  var last: AccountGrant?
  var firstExpiry: Int?
  init(wrongIdentity: Bool = false, renews: Bool = true) {
    self.wrongIdentity = wrongIdentity
    self.renews = renews
  }
  func grant() -> AccountGrant {
    issued += 1
    let initial = issued == 1 || !renews
    let now = Int(Date().timeIntervalSince1970 * 1000)
    if firstExpiry == nil { firstExpiry = now + 1800 }
    let value = AccountGrant(
      environmentID: "host", origin: origin, token: initial ? "initial" : "renewed",
      expiresAt: initial ? firstExpiry! : now + 60_000)
    last = value
    return value
  }
  func respond(_ value: JSONValue) -> JSONValue {
    if value["protocol"].string != nil {
      authentications += 1
      return .object([
        "protocol": .string("zuse-rpc-json-v1"), "authenticated": .bool(true),
        "deviceId": .string(wrongIdentity ? "imposter" : "host"),
        "expiresAt": .number(Double(last!.expiresAt)), "renewed": .bool(authentications > 1),
      ])
    }
    return .object(["id": value["id"], "ok": .object(["deviceId": .string("host")])])
  }
}

@Suite struct AccountTransportTests {
  private func client(_ fixture: AccountFixture) -> RPCClient {
    let incoming = AsyncThrowingStream<Data, Error>.makeStream()
    let transport = AccountTransport(
      expectedID: "host", grant: { await fixture.grant() },
      makeSocket: { _ in
        RPCTransport(
          start: {},
          receive: {
            var iterator = incoming.stream.makeAsyncIterator()
            guard let data = try await iterator.next() else { throw ClientError("Closed") }
            return data
          },
          send: { data in
            let frame = try JSONDecoder().decode(JSONValue.self, from: data)
            let response = await fixture.respond(frame)
            incoming.continuation.yield(try JSONEncoder().encode(response))
          }, close: { incoming.continuation.finish(throwing: ClientError("Closed")) })
      })
    return RPCClient(transport: transport.transport, requestTimeout: .seconds(3), canonical: true)
  }
  @Test func rejectsWrongComputerIdentity() async throws {
    let rpc = client(AccountFixture(wrongIdentity: true))
    await #expect(throws: ClientError.self) { try await rpc.connect() }
    await rpc.close()
  }
  @Test func idleConnectionExpiresWithoutANewerGrant() async throws {
    let rpc = client(AccountFixture(renews: false))
    try await rpc.connect()
    try await Task.sleep(for: .milliseconds(2600))
    await #expect(throws: ClientError.self) { _ = try await rpc.call("EngineInfo") }
    await rpc.close()
  }
  @Test func refusesRemotePlaintextAndRedactsGrant() throws {
    let value = AccountGrant(
      environmentID: "host", origin: "http://host.example", token: "private-secret",
      expiresAt: Int(Date().timeIntervalSince1970 * 1000) + 60_000)
    #expect(throws: ClientError.self) { _ = try value.socketURL() }
    #expect(!value.description.contains("private-secret"))
  }
  @Test func socketURLRequestsDeflateStreamWhenSupported() throws {
    let value = AccountGrant(
      environmentID: "host", origin: "https://host.example", token: "tok",
      expiresAt: Int(Date().timeIntervalSince1970 * 1000) + 60_000)
    let url = try value.socketURL()
    #expect(url.path == "/api/account-rpc")
    if AccountTransport.supportsDeflateStream {
      #expect(url.query == "rpcCompression=deflate-stream-v1")
    } else {
      #expect(url.query == nil)
    }
  }
  @Test func deliversBatchedNewlineSeparatedFramesInOrder() async throws {
    let fixture = AccountFixture()
    let incoming = AsyncThrowingStream<Data, Error>.makeStream()
    let transport = AccountTransport(
      expectedID: "host", grant: { await fixture.grant() },
      makeSocket: { _ in
        RPCTransport(
          start: {},
          receive: {
            var iterator = incoming.stream.makeAsyncIterator()
            guard let data = try await iterator.next() else { throw ClientError("Closed") }
            return data
          },
          send: { data in
            let frame = try JSONDecoder().decode(JSONValue.self, from: data)
            if frame["protocol"].string != nil {
              let response = await fixture.respond(frame)
              incoming.continuation.yield(try JSONEncoder().encode(response))
              return
            }
            let id = frame["id"]
            let batched = try [
              JSONValue.object(["id": id, "item": .object(["seq": .number(1)])]),
              JSONValue.object(["id": id, "item": .object(["seq": .number(2)])]),
              JSONValue.object(["id": id, "done": .bool(true)]),
            ].map { String(decoding: try JSONEncoder().encode($0), as: UTF8.self) }.joined(
              separator: "\n")
            incoming.continuation.yield(Data((batched + "\r\n").utf8))
          }, close: { incoming.continuation.finish(throwing: ClientError("Closed")) })
      })
    let rpc = RPCClient(
      transport: transport.transport, requestTimeout: .seconds(3), canonical: true)
    try await rpc.connect()
    var seqs: [Int] = []
    let stream = try await rpc.stream("Burst", [:])
    for try await item in stream {
      if let seq = item["seq"].int { seqs.append(seq) }
    }
    #expect(seqs == [1, 2])
    await rpc.close()
  }
  #if canImport(zlib)
    @Test func deflateStreamDecoderRoundtripsMultiFrameStreamAndRejectsBombs() throws {
      func encodeStream(_ frames: [Data]) throws -> [Data] {
        var enc = z_stream()
        #if canImport(zlib)
          guard
            deflateInit_(
              &enc, Z_DEFAULT_COMPRESSION, zlibVersion(), Int32(MemoryLayout<z_stream>.size))
              == Z_OK
          else {
            throw ClientError("deflateInit_ failed")
          }
        #endif
        defer { deflateEnd(&enc) }
        var output: [Data] = []
        for raw in frames {
          var encodedChunk = Data()
          try raw.withUnsafeBytes { rawBuf in
            let inBase = rawBuf.bindMemory(to: UInt8.self).baseAddress
            enc.next_in = inBase.map { UnsafeMutablePointer(mutating: $0) }
            enc.avail_in = uInt(raw.count)
            var scratch = [UInt8](repeating: 0, count: max(64, raw.count + 64))
            while true {
              let wrote: Int = try scratch.withUnsafeMutableBytes { outRaw in
                let outPtr = outRaw.bindMemory(to: UInt8.self).baseAddress!
                enc.next_out = outPtr
                enc.avail_out = uInt(outRaw.count)
                let rc = deflate(&enc, Z_SYNC_FLUSH)
                guard rc == Z_OK || rc == Z_BUF_ERROR else { throw ClientError("deflate failed") }
                return outRaw.count - Int(enc.avail_out)
              }
              if wrote > 0 { encodedChunk.append(contentsOf: scratch.prefix(wrote)) }
              if enc.avail_out != 0 { break }
            }
          }
          var frame = Data([0x5A, 0x44])
          var lenLE = UInt32(raw.count).littleEndian
          withUnsafeBytes(of: &lenLE) { frame.append(contentsOf: $0) }
          frame.append(encodedChunk)
          output.append(frame)
        }
        return output
      }

      let rawFrames = (0..<6).map { idx in
        let entries = (0..<8).map { msg in
          """
          {"id":"m-\(idx)-\(msg)","role":"assistant","text":"Streaming chunk \(msg) with repeated workspace vocabulary and status updates."}
          """
        }.joined(separator: "\n")
        return Data(entries.utf8)
      }
      let wireFrames = try encodeStream(rawFrames)
      let rawTotal = rawFrames.reduce(0) { $0 + $1.count }
      let wireTotal = wireFrames.reduce(0) { $0 + $1.count }
      let saved = 100.0 * (1.0 - Double(wireTotal) / Double(rawTotal))
      print(
        "MEASURED_PR15_IOS_DEFLATE raw=\(rawTotal) wire=\(wireTotal) saved=\(String(format: "%.1f", saved))%"
      )
      #expect(wireTotal * 5 < rawTotal)

      let decoder = try DeflateStreamDecoder(maxBytes: 128 * 1024)
      for (wire, expected) in zip(wireFrames, rawFrames) {
        let decoded = try decoder.decode(wire)
        #expect(decoded == expected)
      }

      let smallDecoder = try DeflateStreamDecoder(maxBytes: 1024)
      var bombHeader = Data([0x5A, 0x44])
      var tooBig = UInt32(2048).littleEndian
      withUnsafeBytes(of: &tooBig) { bombHeader.append(contentsOf: $0) }
      bombHeader.append(contentsOf: [0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01])
      #expect(throws: ClientError.self) { _ = try smallDecoder.decode(bombHeader) }
      #expect(throws: ClientError.self) {
        _ = try smallDecoder.decode(Data([0x58, 0x58, 0, 0, 0, 0, 1]))
      }
      #expect(throws: ClientError.self) {
        _ = try smallDecoder.decode(Data([0x5A, 0x44, 0, 0, 0, 0]))
      }
    }
  #endif
}
