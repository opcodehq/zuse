import Foundation
import Testing

@testable import ZuseCore

@Test func stoppingACloudChatNeverWakesItsComputer() {
  let request = CloudTaskCommands.request(
    commandID: "stop-1", sessionID: "s1", command: CanonicalWorkspace.interruptCommand)
  #expect(request["wake"].string == "preserve-sleep")
  #expect(request["action"]["messageId"].string == "message:stop-1")
  #expect(request["action"]["payload"]["kind"].string == "interrupt")
}
