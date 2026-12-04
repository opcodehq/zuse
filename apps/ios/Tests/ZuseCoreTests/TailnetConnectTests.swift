import Foundation
import Testing

@testable import ZuseCore

@Suite struct TailnetConnectTests {
  @Test func namesAndTailnetAddressesBecomeBaseURLs() throws {
    #expect(try TailnetConnect.baseURL("whizzy").absoluteString == "http://whizzy:27657")
    #expect(try TailnetConnect.baseURL("  My-Mac \n").absoluteString == "http://my-mac:27657")
    #expect(
      try TailnetConnect.baseURL("whizzy.tail1234.ts.net").absoluteString
        == "http://whizzy.tail1234.ts.net:27657")
    #expect(try TailnetConnect.baseURL("whizzy.tail1234.ts.net.").port == 27657)
    #expect(
      try TailnetConnect.baseURL("100.101.102.103").absoluteString
        == "http://100.101.102.103:27657")
    #expect(
      try TailnetConnect.baseURL("100.101.102.103:4000").absoluteString
        == "http://100.101.102.103:4000")
    #expect(
      try TailnetConnect.baseURL("http://whizzy:27657/").absoluteString == "http://whizzy:27657")
    #expect(try TailnetConnect.baseURL("studio.local").port == 27657)
    #expect(try TailnetConnect.baseURL("192.168.1.4").port == 27657)
    #expect(try TailnetConnect.baseURL("fd7a:115c:a1e0::1").port == 27657)
    #expect(try TailnetConnect.baseURL("[fd7a:115c:a1e0::1]:4000").port == 4000)
  }

  @Test func httpsInputsUseNativeTransport() throws {
    for input in [
      "https://studio.tail1234.ts.net", "https://studio.tail1234.ts.net/",
      " \nHTTPS://STUDIO.TAIL1234.TS.NET/ \t",
    ] {
      #expect(
        try TailnetConnect.baseURL(input).absoluteString
          == "http://studio.tail1234.ts.net:27657")
    }
    #expect(try TailnetConnect.baseURL("https://whizzy").absoluteString == "http://whizzy:27657")
    #expect(
      try TailnetConnect.baseURL("https://studio.tail1234.ts.net:4000/").absoluteString
        == "http://studio.tail1234.ts.net:4000")
  }

  @Test func publicOrMalformedAddressesAreRefused() {
    for input in [
      "", "example.com", "8.8.8.8", "100.128.0.1", "ftp://whizzy",
      "whizzy/path", "whizzy?x=1", "user@whizzy", "my mac", "my_mac", "-mac", "whizzy:0",
      "whizzy:70000", "100.101.102", "2001:db8::1",
      "https://example.com", "https://8.8.8.8", "https://", "https://user:pass@studio",
      "https://studio/path", "https://studio?x=1", "https://studio#fragment",
      "https://studio:0", "https://studio:70000", "https://my mac",
    ] {
      #expect(throws: ClientError.self, "\(input)") { try TailnetConnect.baseURL(input) }
    }
  }

  @Test func hostInfoMustComeFromZuseTakingRequests() throws {
    let base = try TailnetConnect.baseURL("whizzy")
    let good = Data(
      #"{"v":1,"service":"zuse","name":"whizzy","deviceId":"d1","requests":true}"#.utf8)
    let info = try TailnetConnect.decodeHost(good, status: 200, base: base)
    #expect(info.name == "whizzy")
    #expect(info.deviceId == "d1")
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeHost(Data(#"{"service":"other"}"#.utf8), status: 200, base: base)
    }
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeHost(Data("<html>".utf8), status: 200, base: base)
    }
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeHost(good, status: 404, base: base)
    }
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeHost(
        Data(#"{"v":1,"service":"zuse","name":"whizzy","requests":false}"#.utf8), status: 200,
        base: base)
    }
  }

  @Test func requestsDecodePendingAndApprovedReplies() throws {
    let pending = try TailnetConnect.decodeRequest(
      Data(#"{"id":"r1","secret":"s1","code":"123 456","status":"pending"}"#.utf8), status: 202)
    #expect(pending == .init(id: "r1", secret: "s1", code: "123 456", link: nil))
    let approved = try TailnetConnect.decodeRequest(
      Data(
        #"{"id":"r1","secret":"s1","code":"123 456","status":"approved","link":"http://100.101.102.103:27657/#pair=abc"}"#
          .utf8), status: 202)
    #expect(approved.link == "http://100.101.102.103:27657/#pair=abc")
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeRequest(Data(#"{"status":"pending"}"#.utf8), status: 202)
    }
  }

  @Test func refusalsShowTheComputersMessage() {
    func message(_ body: () throws -> TailnetConnect.PairRequest) -> String? {
      do {
        _ = try body()
        return nil
      } catch {
        return (error as? ClientError)?.message
      }
    }
    let body = Data(#"{"error":"Turn on Tailscale on this computer first."}"#.utf8)
    #expect(
      message { try TailnetConnect.decodeRequest(body, status: 403) }
        == "Turn on Tailscale on this computer first.")
    #expect(
      message { try TailnetConnect.decodeRequest(Data(), status: 429) }?.contains("Too many")
        == true)
  }

  @Test func statusRepliesDecode() throws {
    #expect(
      try TailnetConnect.decodeStatus(Data(#"{"status":"pending"}"#.utf8), status: 200) == .pending)
    #expect(
      try TailnetConnect.decodeStatus(
        Data(#"{"status":"approved","link":"http://h/#pair=x"}"#.utf8), status: 200)
        == .approved(link: "http://h/#pair=x"))
    #expect(
      try TailnetConnect.decodeStatus(Data(#"{"status":"denied"}"#.utf8), status: 200) == .denied)
    #expect(
      try TailnetConnect.decodeStatus(Data(#"{"status":"expired"}"#.utf8), status: 404) == .expired)
    #expect(try TailnetConnect.decodeStatus(Data(), status: 404) == .expired)
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeStatus(Data(#"{"status":"approved"}"#.utf8), status: 200)
    }
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeStatus(Data(#"{"status":"weird"}"#.utf8), status: 200)
    }
    #expect(throws: ClientError.self) {
      try TailnetConnect.decodeStatus(Data(#"{"error":"bad secret"}"#.utf8), status: 401)
    }
  }

  @Test func invitationsKeepTheirOtherAddresses() throws {
    let wire: JSONValue = .object([
      "v": .number(1), "id": .string(String(repeating: "0", count: 32)),
      "secret": .string(String(repeating: "A", count: 43)),
    ])
    func base64url(_ data: Data) -> String {
      data.base64EncodedString().replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
    let via = base64url(Data(#"["https://box.tail1.ts.net"]"#.utf8))
    let invitation =
      "http://100.100.1.1:27657/#pair=" + base64url(try JSONEncoder().encode(wire)) + "&via=" + via
    #expect(PairingLink.isNativeInvitation(invitation))
    #expect(try InvitationLink(invitation).host == "100.100.1.1")
    #expect(InvitationLink.extract(from: "Open \(invitation) on your phone") == invitation)
    var components = URLComponents(string: "zuse://pair")!
    components.queryItems = [URLQueryItem(name: "link", value: invitation)]
    #expect(PairingDeepLink.invitation(from: try #require(components.url)) == invitation)
    #expect(PairingDeepLink.destination(invitation) == "100.100.1.1:27657")
  }
}
