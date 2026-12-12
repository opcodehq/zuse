import Foundation
import Testing

@testable import ZuseCore

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

private let fragment =
  "eyJ2IjoxLCJpZCI6IjAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwMDAwIiwic2VjcmV0IjoiQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQSJ9"

@Test func remoteCommandStringsStayQuoteSafe() throws {
  #expect(RemoteZuse.safeLabel("Ann's iPhone; rm -rf ~") == "Ann s iPhone rm -rf")
  #expect(RemoteZuse.safeLabel("'''") == "Phone")
  #expect(RemoteZuse.quote("a'b") == #"'a'\''b'"#)
  #expect(RemoteZuse.pair(label: "Ann's iPhone").contains("--label 'Ann s iPhone'"))
  #expect(RemoteZuse.pair(label: "x").contains("zuse pair --json"))
  #expect(RemoteZuse.startInBackground.contains("nohup zuse serve"))
  #expect(RemoteZuse.installService == "zuse daemon install --serve")
  let install = try RemoteZuse.installKey("ecdsa-sha2-nistp256 AAAA phone")
  #expect(install.contains("authorized_keys"))
  #expect(throws: ClientError.self) { try RemoteZuse.installKey("ssh-ed25519 AAAA x'; rm") }
}
