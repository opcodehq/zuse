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

@Test func pairingAgainReplacesEveryOlderEntryOfThatComputer() {
  func paired(_ address: String, id: String?) -> RemoteConnection {
    RemoteConnection(address: address, token: "", environmentID: id)
  }
  let next = paired("ws://10.0.0.5:27657/api/paired-rpc/new", id: "studio")
  let saved = ConnectionProfiles.saving(
    next,
    in: [
      paired("ws://10.0.0.9:27657/api/paired-rpc/moved", id: "studio"),
      // Never got to say who it is, at the same address.
      paired("ws://10.0.0.5:27657/api/paired-rpc/failed", id: nil),
      paired("ws://10.0.0.5:9000/api/paired-rpc/port", id: nil),
      // Another computer that had this address before.
      paired("ws://10.0.0.5:27657/api/paired-rpc/other", id: "laptop"),
    ])
  #expect(saved.map(\.environmentID) == ["studio", nil, "laptop"])
  #expect(saved[1].address.contains(":9000"))
}

@Test func aComputerOnTheAccountAndPairedIsListedOnce() throws {
  let environments = try JSONDecoder().decode(
    [RemoteEnvironment].self,
    from: Data(
      #"[{"environmentId":"studio","providerKind":"desktop"},{"environmentId":"laptop","providerKind":"desktop"}]"#
        .utf8))
  let paired = RemoteConnection(address: "ws://10.0.0.5:1/a", token: "", environmentID: "studio")
  let unverified = RemoteConnection(address: "ws://10.0.0.6:1/a", token: "")
  #expect(
    ConnectionProfiles.unpaired(environments, besides: [paired, unverified]).map(\.id)
      == ["laptop"])
  #expect(ConnectionProfiles.unpaired(environments, besides: []).count == 2)
}

@Test func onlyAnOfflineTwinOfAConnectedComputerLooksOutdated() {
  func listed(_ key: String, _ name: String, at endpoint: String? = nil, on: Bool = false)
    -> ListedComputer
  {
    ListedComputer(key: key, name: name, endpoint: endpoint, connected: on)
  }
  #expect(
    ListedComputer.outdated([
      listed("old", "Studio.local"), listed("new", "studio", at: "10.0.0.5:1", on: true),
      listed("moved", "Renamed", at: "10.0.0.5:1"), listed("laptop", "Laptop", at: "10.0.0.6:1"),
    ]) == ["old": "new", "moved": "new"])
  // Both off: neither is known to be the current one. Both on: they are two computers.
  #expect(ListedComputer.outdated([listed("a", "Studio"), listed("b", "Studio")]).isEmpty)
  #expect(
    ListedComputer.outdated([listed("a", "Studio", on: true), listed("b", "Studio", on: true)])
      .isEmpty)
  // Computers without a name have nothing in common.
  #expect(
    ListedComputer.outdated([listed("a", "Computer"), listed("b", "Computer", on: true)]).isEmpty)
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
