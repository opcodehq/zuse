import Foundation
import Testing

@testable import ZuseCore

@Test func existingSingleComputerCredentialsRemainDecodable() throws {
  let data = Data(#"{"address":"wss://mac.example/rpc","token":"zt_old"}"#.utf8)
  let computer = try JSONDecoder().decode(RemoteConnection.self, from: data)
  #expect(computer.label == nil)
  #expect(computer.environmentID == nil)
  #expect(computer.displayName == "mac.example")
}

@Test func computersWithoutANameAreToldApartByTheirAddress() {
  func named(_ label: String?) -> String {
    RemoteConnection(address: "wss://mac.example/rpc", token: "", label: label).displayName
  }
  #expect(named("Studio") == "Studio")
  // Earlier versions saved every unnamed computer as "Computer".
  #expect(named("Computer") == "mac.example")
  #expect(named(" ") == "mac.example")
  #expect(ConnectedComputer(id: "a", label: "Studio", routes: []).displayName == "Studio")
  let routed = ConnectedComputer(
    id: "a", label: "Computer", routes: [.init(kind: "account", label: "Build box")])
  #expect(routed.displayName == "Build box")
}

@Suite struct NativeInvitationProfileTests {
  @Test func nativeCapabilityStaysOutOfDisplayAndIdentity() throws {
    let wire: JSONValue = .object([
      "v": .number(1), "id": .string(String(repeating: "0", count: 32)),
      "secret": .string(String(repeating: "A", count: 43)),
    ])
    let encoded = try JSONEncoder().encode(wire).base64EncodedString().replacingOccurrences(
      of: "+", with: "-"
    ).replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    let invitation = "https://host.example/#pair=" + encoded
    #expect(PairingLink.isNativeInvitation(invitation))
    #expect(!PairingLink.isNativeInvitation("https://host.example/#pair=123456"))
    let connection = RemoteConnection(
      address: "wss://host.example/api/paired-rpc/" + String(repeating: "0", count: 32), token: "",
      pairingLink: invitation)
    #expect(!connection.id.contains(encoded))
    #expect(!connection.displayName.contains(encoded))
    #expect(
      try JSONDecoder().decode(RemoteConnection.self, from: JSONEncoder().encode(connection))
        .pairingLink == invitation)
    #expect(try connection.validated().pairingLink == invitation)
  }
}
