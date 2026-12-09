import Foundation
import Testing

@testable import ZuseCore

@Test func cloudRunsAreSentAsTaskRelativeServerAdmittedSubmits() throws {
  let run: JSONValue = .object([
    "kind": .string("run"), "messageId": .string("m1"),
    "request": .object([
      "prompt": .string("Fix the tests"), "attachments": .array([]),
      "harness": .string("claude"), "cwd": .string("/workspace/repo"),
      "model": .string("opus"), "reasoning": .null, "modelOptions": .object([:]),
      "sandbox": .string("ask"), "plan": .bool(false), "autoApprove": .bool(false),
      "resume": .string("harness-session-on-another-computer"),
    ]),
  ])
  let request = CloudTaskCommands.request(commandID: "send-m1", sessionID: "s1", command: run)
  #expect(request["commandId"].string == "send-m1")
  #expect(request["sessionId"].string == "s1")
  #expect(request["wake"].string == "explicit-resume")
  let action = request["action"]
  #expect(action["type"].string == "submit")
  #expect(action["messageId"].string == "m1")
  let sent = action["payload"]["request"]
  // A cloud run starts in its task's folder and never resumes another computer's session.
  #expect(sent["cwd"].string == ".")
  #expect(sent["resume"] == .null)
  #expect(sent["plan"] == nil || sent["plan"] == .null)
  #expect(sent["prompt"].string == "Fix the tests")
  #expect(sent["harness"].string == "claude")
  // Plan mode, when on, is kept.
  let planned = run.setting(
    "request", to: run["request"].setting("plan", to: .bool(true)))
  let kept = CloudTaskCommands.request(commandID: "c", sessionID: "s1", command: planned)
  #expect(kept["action"]["payload"]["request"]["plan"] == .bool(true))
}

@Test func stoppingACloudChatNeverWakesItsComputer() {
  let request = CloudTaskCommands.request(
    commandID: "stop-1", sessionID: "s1", command: CanonicalWorkspace.interruptCommand)
  #expect(request["wake"].string == "preserve-sleep")
  #expect(request["action"]["messageId"].string == "message:stop-1")
  #expect(request["action"]["payload"]["kind"].string == "interrupt")
}
