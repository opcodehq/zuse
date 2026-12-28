import Foundation
import XCTest

@testable import ZuseCore

final class TailnetTests: XCTestCase {
  func testClassifiesTailnetHosts() {
    XCTAssertTrue(TailnetRouting.isTailnetHost("100.64.0.1"))
    XCTAssertTrue(TailnetRouting.isTailnetHost("100.127.255.254"))
    XCTAssertTrue(TailnetRouting.isTailnetHost("box.tail1234.ts.net"))
    XCTAssertTrue(TailnetRouting.isTailnetHost("fd7a:115c:a1e0::1"))
    XCTAssertTrue(TailnetRouting.isTailnetHost("[fd7a:115c:a1e0::1]"))

    XCTAssertFalse(TailnetRouting.isTailnetHost("192.168.1.20"))
    XCTAssertFalse(TailnetRouting.isTailnetHost("100.63.0.1"))
    XCTAssertFalse(TailnetRouting.isTailnetHost("100.128.0.1"))
    XCTAssertFalse(TailnetRouting.isTailnetHost("zuse.sh"))
  }

  func testHoldsDialsOnlyWhileTheNodeIsAboutToBeUsable() {
    func hold(
      active: Bool = true, startingUp: Bool = false, waking: Bool = false, state: String
    ) -> Bool {
      TailnetManager.shouldHold(
        active: active, startingUp: startingUp, waking: waking, state: state)
    }
    XCTAssertTrue(hold(state: "starting"))
    XCTAssertTrue(hold(startingUp: true, state: "stopped"))
    XCTAssertTrue(hold(waking: true, state: "running"))

    XCTAssertFalse(hold(state: "running"))
    // Waiting can't help until the user signs in or is approved.
    XCTAssertFalse(hold(state: "needs_login"))
    XCTAssertFalse(hold(state: "needs_approval"))
    XCTAssertFalse(hold(state: "stopped"))
    XCTAssertFalse(hold(active: false, startingUp: true, state: "starting"))
  }

  func testOtherAddressesAreNeverHeld() {
    XCTAssertFalse(TailnetManager.shared.holds(URL(string: "ws://192.168.1.20:27657")!))
    XCTAssertFalse(TailnetManager.shared.holds(URL(string: "wss://zuse.sh")!))
  }

  func testDecodesTailnetStatusJSON() throws {
    let raw = """
      {"state":"needs_login","authUrl":"https://login.tailscale.com/a/abc","ips":["100.100.1.5"],"dnsName":"mac.tail1.ts.net"}
      """
    let status = try JSONDecoder().decode(TailnetStatus.self, from: Data(raw.utf8))
    XCTAssertTrue(status.needsLogin)
    XCTAssertFalse(status.isRunning)
    XCTAssertEqual(status.authUrl, "https://login.tailscale.com/a/abc")
    XCTAssertEqual(status.ips, ["100.100.1.5"])
    XCTAssertEqual(status.dnsName, "mac.tail1.ts.net")
  }
}
