import XCTest
import ZuseCore

@testable import Zuse_Native

/// The sender suite (crates/protocol/fixtures/messages/sender-suite): every scenario run through
/// the app's own model against the real `fake-messages` server, and once more per step with the
/// app killed and reopened there. The app's cloud requests are forwarded to the server as they
/// are; a request that gets no answer fails the way a timeout does.
///
/// Two things here are the driver's own, because a phone has no such step after Send: a file is
/// uploaded when it is attached (the driver's `PUT /uploads/{name}`, until it is taken), and
/// there is no edit of a waiting message (the driver asks the server itself).
@MainActor final class SenderSuiteTests: XCTestCase {

  private final class Wire: @unchecked Sendable {
    private let lock = NSLock()
    private var isOffline = false
    private var isDead = false
    private var flying = 0
    private var limit = 0.4
    let port: Int
    init(port: Int) { self.port = port }
    var offline: Bool {
      get { lock.withLock { isOffline } }
      set { lock.withLock { isOffline = newValue } }
    }
    /// The app is gone: a request of its that had not left yet never does.
    var dead: Bool {
      get { lock.withLock { isDead } }
      set { lock.withLock { isDead = newValue } }
    }
    var attempt: Double {
      get { lock.withLock { limit } }
      set { lock.withLock { limit = newValue } }
    }
    var inFlight: Int { lock.withLock { flying } }

    /// One request to the server; status 0 when nothing came back.
    func call(_ method: String, _ target: String, _ body: Data? = nil, limit: Double = 5) -> (
      Int, String
    ) {
      let curl = Process()
      curl.executableURL = URL(fileURLWithPath: "/usr/bin/curl")
      curl.arguments = [
        "-s", "-m", String(limit), "-X", method, "-H", "Content-Type: application/json",
        "--data-binary", "@-", "-w", "\n%{http_code}", "http://127.0.0.1:\(port)\(target)",
      ]
      let input = Pipe()
      let output = Pipe()
      curl.standardInput = input
      curl.standardOutput = output
      curl.standardError = FileHandle.nullDevice
      guard (try? curl.run()) != nil else { return (0, "") }
      input.fileHandleForWriting.write(body ?? Data())
      try? input.fileHandleForWriting.close()
      let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
      curl.waitUntilExit()
      guard curl.terminationStatus == 0, let cut = text.lastIndex(of: "\n") else { return (0, "") }
      return (Int(text[text.index(after: cut)...]) ?? 0, String(text[..<cut]))
    }
    /// The app's request, as the server answers it.
    func forward(_ request: URLRequest) -> (Int, String)? {
      guard let url = request.url else { return nil }
      if url.path.hasSuffix("/task-history") { return (200, #"{"source":"admission"}"#) }
      guard url.path.contains("/conversations/"), url.path.contains("/messages") else { return nil }
      if offline || dead { return (0, "") }
      lock.withLock { flying += 1 }
      defer { lock.withLock { flying -= 1 } }
      return call(
        request.httpMethod ?? "GET", url.path + (url.query.map { "?" + $0 } ?? ""),
        Self.body(of: request), limit: attempt)
    }
    func json(_ method: String, _ target: String, _ body: JSONValue? = nil) -> JSONValue {
      let reply = call(method, target, body.flatMap { try? JSONEncoder().encode($0) })
      return (try? JSONDecoder().decode(JSONValue.self, from: Data(reply.1.utf8))) ?? .null
    }
    private static func body(of request: URLRequest) -> Data? {
      if let data = request.httpBody { return data }
      guard let stream = request.httpBodyStream else { return nil }
      stream.open()
      defer { stream.close() }
      var data = Data()
      var buffer = [UInt8](repeating: 0, count: 4096)
      while true {
        let count = stream.read(&buffer, maxLength: buffer.count)
        guard count > 0 else { return data }
        data.append(buffer, count: count)
      }
    }
  }
  /// What the server printed so far.
  private final class Said: @unchecked Sendable {
    private let lock = NSLock()
    private var printed = ""
    private var done = false
    var text: String { lock.withLock { printed } }
    /// True the first time a whole line is there.
    func add(_ data: Data) -> Bool {
      lock.withLock {
        guard !done else { return false }
        printed += String(decoding: data, as: UTF8.self)
        done = printed.contains("\n")
        return done
      }
    }
  }
  private struct Sent {
    let id: String
    let workspace: String
    let session: String
    let text: String
    let files: [JSONValue]
    /// Its draft went out again as another message.
    var sentAgain = false
  }

  nonisolated(unsafe) private static var server: Process?
  nonisolated(unsafe) private static var wire: Wire?
  nonisolated(unsafe) private static var scenarios: [JSONValue] = []
  nonisolated(unsafe) private static var problem: String?

  /// Builds and starts the server once, and reads the scenarios beside it.
  nonisolated override class func setUp() {
    let scripts = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
      .deletingLastPathComponent().appendingPathComponent("scripts")
    func shell(_ script: String) -> String? {
      let run = Process()
      run.executableURL = URL(fileURLWithPath: "/bin/bash")
      run.arguments = [scripts.appendingPathComponent(script).path]
      var environment = ProcessInfo.processInfo.environment
      let home = environment["HOME"] ?? NSHomeDirectory()
      environment["PATH"] =
        "\(home)/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:"
        + (environment["PATH"] ?? "")
      run.environment = environment
      let output = Pipe()
      run.standardOutput = output
      // Kept in a file, so that a long build error never fills a pipe nobody reads yet.
      let errors = FileManager.default.temporaryDirectory.appendingPathComponent(
        "\(UUID().uuidString).log")
      FileManager.default.createFile(atPath: errors.path, contents: nil)
      defer { try? FileManager.default.removeItem(at: errors) }
      run.standardError = try? FileHandle(forWritingTo: errors)
      do { try run.run() } catch {
        problem = "scripts/\(script) did not start: \(error)"
        return nil
      }
      let text = String(decoding: output.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
      run.waitUntilExit()
      guard run.terminationStatus == 0 else {
        let said = (try? Data(contentsOf: errors)).map { String(decoding: $0, as: UTF8.self) } ?? ""
        problem = "scripts/\(script) exited with \(run.terminationStatus): \(said.suffix(4000))"
        return nil
      }
      return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }
    // Built before the tests where there is a step for it (CI). Asked for again from in here,
    // it took as long as a first build (run 51448257480: 4 minutes in the step, 6 in here).
    let built = ProcessInfo.processInfo.environment["ZUSE_FAKE_MESSAGES"]
    guard let binary = built ?? shell("fake-messages.sh") else { return }
    let folder = scripts.appendingPathComponent(
      "../../../crates/protocol/fixtures/messages/sender-suite")
    scenarios = ((try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? [])
      .filter { $0.hasSuffix(".json") }.sorted().compactMap {
        try? JSONDecoder().decode(
          JSONValue.self, from: Data(contentsOf: folder.appendingPathComponent($0)))
      }
    let fake = Process()
    fake.executableURL = URL(fileURLWithPath: binary)
    fake.arguments = ["--port", "0"]
    let output = Pipe()
    fake.standardOutput = output
    guard (try? fake.run()) != nil else {
      problem = "\(binary) did not start"
      return
    }
    server = fake
    // Its first line says where it listens; whatever else it prints is read and dropped, so it
    // never waits on a full pipe. A server that says nothing fails here rather than hanging.
    let said = Said()
    let ready = DispatchSemaphore(value: 0)
    output.fileHandleForReading.readabilityHandler = { handle in
      if said.add(handle.availableData) { ready.signal() }
    }
    guard ready.wait(timeout: .now() + 30) == .success else {
      problem = "the fake server said nothing within 30 seconds"
      return
    }
    let line = said.text
    guard
      let port = line.split(separator: "\n").first?.split(separator: ":").last.flatMap({
        Int($0)
      })
    else {
      problem = "the fake server did not say where it listens: \(line)"
      return
    }
    wire = Wire(port: port)
  }
  nonisolated override class func tearDown() {
    server?.terminate()
    CloudPreview.answers = nil
    CloudPreview.archives = nil
    CloudPreview.backoff = nil
  }

  private var model: WorkspaceModel!
  private var sent: [String: Sent] = [:]
  private var opened: [(workspace: String, session: String)] = []
  private var failures: [String] = []

  func testEveryScenarioAndEachWithTheAppKilledAtEveryStep() async throws {
    // Every wait below has its own bound; this one is for the whole test, should one be missed.
    executionTimeAllowance = 60 * 60
    let wire = try XCTUnwrap(Self.wire, Self.problem ?? "no server")
    XCTAssertGreaterThanOrEqual(Self.scenarios.count, 29, "scenarios read")
    AIConsent.shared.allowed = true
    CloudPreview.answers = { wire.forward($0) }
    var ran = 0
    var failed: [String: Int] = [:]
    let repeats =
      ProcessInfo.processInfo.environment["ZUSE_SENDER_SUITE_REPEATS"].flatMap(Int.init) ?? 1
    for _ in 0..<max(repeats, 1) {
     for scenario in Self.scenarios {
      let name = scenario["name"].string ?? "?"
      let steps = scenario["client"].array
      var kills: [Int?] = [nil]
      if scenario["killAtEachStep"].bool { kills += steps.indices.map { Optional($0) } }
      for kill in kills {
        let run = name + (kill.map { " killed after step \($0 + 1)" } ?? "")
        try await play(scenario, killAfter: kill, on: wire)
        for failure in failures { XCTFail("\(run): \(failure)") }
        print("sender-suite: \(failures.isEmpty ? "passed" : "FAILED") \(run)")
        if !failures.isEmpty { failed[run, default: 0] += 1 }
        ran += 1
      }
     }
    }
    print("sender-suite: \(Self.scenarios.count) scenarios, \(repeats) times, \(ran) runs")
    for (run, count) in failed.sorted(by: { $0.key < $1.key }) {
      print("sender-suite: failed \(count) of \(repeats): \(run)")
    }
    print("sender-suite: \(failed.values.reduce(0, +)) failed runs of \(ran)")
  }

  private func play(_ scenario: JSONValue, killAfter: Int?, on wire: Wire) async throws {
    failures = []
    sent = [:]
    opened = []
    wire.offline = false
    wire.attempt = Double(scenario["timing"]["attemptMs"].int ?? 400) / 1000
    CloudPreview.backoff = scenario["timing"]["backoffMs"].array.compactMap(\.int).map {
      Duration.milliseconds($0)
    }
    CloudPreview.archives = FileManager.default.temporaryDirectory.appendingPathComponent(
      "ZuseSenderSuite-" + UUID().uuidString)
    _ = wire.call("POST", "/__fake/reset")
    _ = wire.json("POST", "/__fake/script", .object(["rules": scenario["server"]]))
    model = WorkspaceModel()
    wire.dead = false
    for (index, step) in scenario["client"].array.enumerated() {
      guard await perform(step, on: wire) else { break }
      if index == killAfter, failures.isEmpty {
        await kill(wire)
        await restart(wire)
      }
    }
    if failures.isEmpty { await expect(scenario["expect"], killed: killAfter != nil, on: wire) }
    await kill(wire)
  }

  /// The app is gone, with no chance to finish anything: what was on its way has arrived or not.
  private func kill(_ wire: Wire) async {
    wire.dead = true
    await model.stopOutboxes()
    _ = await until { wire.inFlight == 0 }
  }
  /// The app again, from what it saved, as a launch does it: no chat is opened.
  private func restart(_ wire: Wire) async {
    model = WorkspaceModel()
    wire.dead = false
    opened = []
    await model.refreshCloud(reportErrors: false)
  }
  private func open(_ workspace: String, _ session: String) async {
    opened.removeAll { $0 == (workspace, session) }
    opened.append((workspace, session))
    model.openCloud(workspaceID: workspace, sessionID: session)
    if model.selectedSession?.id != session {
      model.selectSession(
        SessionRow(
          id: session, projectId: "p", title: session, providerId: "", model: "", worktreeId: nil))
    }
    if !(await until { self.model.canSend && self.model.selectedSession?.id == session }) {
      failures.append("\(workspace)/\(session) did not open: \(model.error ?? "-")")
    }
  }
  private func until(_ seconds: Double = 10, _ condition: () async -> Bool) async -> Bool {
    let end = ContinuousClock.now.advanced(by: .seconds(seconds))
    while ContinuousClock.now < end {
      if await condition() { return true }
      try? await Task.sleep(for: .milliseconds(20))
    }
    return await condition()
  }
  private func saved(_ message: Sent) async -> SessionArchive? {
    try? await model.makeArchive(for: .cloud(message.workspace)).load(message.session)
  }
  /// Where a message is on this device: still being sent, a draft again, or neither (the
  /// server's).
  private func place(_ message: Sent) async -> String {
    guard let saved = await saved(message) else { return "unreadable" }
    let row = saved.outbox?.first { $0.id == message.id }
    if let row, row.refusal == nil { return "sending" }
    let files = saved.attachments ?? []
    let drafted =
      saved.draft.contains(message.text) && message.files.allSatisfy(files.contains)
    return drafted ? "draft" : "record"
  }

  private func perform(_ step: JSONValue, on wire: Wire) async -> Bool {
    let label = step["label"].string ?? ""
    switch step["step"].string {
    case "send":
      let workspace = step["workspace"].string ?? opened.last?.workspace ?? "ws-1"
      let session = step["session"].string ?? "session-1"
      if opened.last.map({ $0 != (workspace, session) }) ?? true { await open(workspace, session) }
      // A phone's files are on the chat's computer by the time Send is tapped: attaching one
      // uploads it, again if that failed.
      var files: [JSONValue] = []
      for file in step["files"].array {
        let name = file["name"].string ?? "file"
        let bytes = Data(repeating: 7, count: file["bytes"].int ?? 1)
        let taken = await until { wire.call("PUT", "/uploads/" + name, bytes).0 == 200 }
        if !taken { failures.append("\(name) was never uploaded") }
        files.append(.object(["path": .string("/home/zuse/uploads/" + name)]))
      }
      // What an earlier message left in the composer is set aside while this one is written.
      let aside = (model.draft, model.attachments)
      model.attachments = files
      model.draft = step["text"].string ?? ""
      let id = await model.send()
      model.draft = [aside.0, model.draft].filter { !$0.isEmpty }.joined(separator: "\n\n")
      model.attachments = aside.1 + model.attachments
      model.persistDraft(immediate: true)
      guard let id else {
        failures.append("send \(label) saved nothing: \(model.error ?? "-")")
        return false
      }
      sent[label] = Sent(
        id: id, workspace: workspace, session: session, text: step["text"].string ?? "",
        files: files)
    case "send-draft":
      // The draft a message became goes out as a new one: its text changed, its files as
      // they are, uploaded by nobody again.
      guard let of = sent[step["of"].string ?? ""] else { return false }
      if opened.last.map({ $0 != (of.workspace, of.session) }) ?? true {
        await open(of.workspace, of.session)
      }
      let drafted = await until { self.model.draft.contains(of.text) }
      guard drafted else {
        failures.append("no draft of \(step["of"].string ?? "?") to send")
        return false
      }
      let files = model.attachments
      model.draft = step["text"].string ?? ""
      guard let id = await model.send() else {
        failures.append("send-draft \(label) saved nothing: \(model.error ?? "-")")
        return false
      }
      sent[step["of"].string ?? ""]?.sentAgain = true
      sent[label] = Sent(
        id: id, workspace: of.workspace, session: of.session, text: step["text"].string ?? "",
        files: files)
      if files != of.files { failures.append("\(label) went without the files of its draft") }
    case "act":
      guard let message = sent[label] else { return false }
      if step["verb"].string == "edit" {
        // Not something a phone offers: the driver asks, and the app's message must stay as
        // it is.
        let target = CloudMessages.actPath(
          workspaceID: message.workspace, sessionID: message.session, messageID: message.id)
        let record = wire.json(
          "GET",
          CloudMessages.path(workspaceID: message.workspace, sessionID: message.session)
            + "?ids=" + message.id
        )["records"].array.first
        let revision = (record?["revision"].int ?? 0) - (step["stale"].bool ? 1 : 0)
        _ = wire.json(
          "POST", target,
          .object([
            "verb": .string("edit"), "content": .object(["text": step["text"]]),
            "revision": .number(Double(revision)),
          ]))
        return true
      }
      guard step["verb"].string == "cancel" else {
        failures.append("act \(step["verb"].string ?? "?") on \(label) is not a phone's to do")
        return false
      }
      if opened.last.map({ $0 != (message.workspace, message.session) }) ?? true {
        await open(message.workspace, message.session)
      }
      // A person takes back what the chat shows: a row of this device, or the server's record.
      _ = await until {
        if self.model.hasRecord(message.id) { return true }
        return await self.place(message) == "sending"
      }
      // Remove discards; otherwise the message is taken back to be written again.
      await model.cancelMessage(
        message.id, in: message.session, text: message.text, toEdit: !step["discard"].bool)
    case "kill": await kill(wire)
    case "restart": await restart(wire)
    case "offline": wire.offline = true
    case "online": wire.offline = false
    case "open-workspace": await open(step["workspace"].string ?? "ws-1", "session-1")
    case "settle":
      let settled = await until {
        for message in self.sent.values {
          if await self.place(message) == "sending" { return false }
        }
        return true
      }
      if !settled { failures.append("never settled") }
    case "wait-requests":
      let route = step["route"].string ?? ""
      let count = step["count"].int ?? 1
      let arrived = await until {
        wire.json("GET", "/__fake/log")["requests"].array.filter { $0["route"].string == route }
          .count >= count
      }
      if !arrived { failures.append("fewer than \(count) \(route) requests") }
    case "advance":
      guard let message = sent[label] else { return false }
      _ = wire.json(
        "POST", "/__fake/advance",
        .object([
          "workspace": .string(message.workspace), "session": .string(message.session),
          "messageId": .string(message.id), "state": step["state"],
        ]))
    case "script": _ = wire.json("POST", "/__fake/script", .object(["rules": step["server"]]))
    default: failures.append("unknown step \(step["step"].string ?? "?")")
    }
    return failures.isEmpty
  }

  /// Checks what the server has and what this device shows, for as long as the suite allows.
  private func expect(_ expect: JSONValue, killed: Bool, on wire: Wire) async {
    var wrong: [String] = []
    _ = await until {
      wrong = await self.differences(expect, killed: killed, on: wire)
      return wrong.isEmpty
    }
    failures += wrong
  }
  private func differences(_ expect: JSONValue, killed: Bool, on wire: Wire) async -> [String] {
    var wrong: [String] = []
    let log = wire.json("GET", "/__fake/log")
    let labels = Dictionary(uniqueKeysWithValues: sent.map { ($0.value.id, $0.key) })
    func named(_ ids: [JSONValue]) -> [String] {
      ids.map { labels[$0["messageId"].string ?? $0.string ?? ""] ?? "?" }
    }
    func fields(_ value: JSONValue) -> [String: JSONValue] {
      if case .object(let fields) = value { return fields }
      return [:]
    }
    if expect["accepted"] != .null {
      // Chats are sent independently, so which of two chats' messages the server took first is
      // nobody's to promise: the order is held within each chat, and the messages as a set.
      func chats(_ labels: [String]) -> [String: [String]] {
        Dictionary(grouping: labels) { label in
          sent[label].map { $0.workspace + "/" + $0.session } ?? "?"
        }
      }
      let accepted = named(log["accepted"].array)
      let wanted = expect["accepted"].array.compactMap(\.string)
      if chats(accepted) != chats(wanted) {
        wrong.append("accepted \(accepted), expected \(wanted)")
      }
    }
    if expect["cancelledUnseen"] != .null {
      let unseen = named(log["cancelledUnseen"].array)
      let wanted = expect["cancelledUnseen"].array.compactMap(\.string)
      if unseen != wanted { wrong.append("cancelled unseen \(unseen), expected \(wanted)") }
    }
    for (label, state) in fields(expect["states"]) {
      let has = log["accepted"].array.first { $0["messageId"].string == sent[label]?.id }
      if has?["state"] != state {
        wrong.append("\(label) is \(has?["state"].string ?? "missing") on the server")
      }
    }
    for (label, end) in fields(expect["client"]) {
      guard let message = sent[label] else {
        wrong.append("\(label) was never sent")
        continue
      }
      let here = await place(message)
      // A draft that went out again is no draft any more; a discarded message is nowhere.
      let wanted =
        end.string == "discarded" || (end.string == "draft" && message.sentAgain)
        ? "record" : end.string
      if here != wanted {
        wrong.append("\(label) is \(here) here, expected \(end.string ?? "?")")
      }
      // A record is shown from the records read, where its chat is the open one.
      let isOpen = opened.last.map { $0 == (message.workspace, message.session) } ?? false
      if end.string == "record", isOpen, !model.hasRecord(message.id) {
        wrong.append("\(label) is not among the records read")
      }
      if end.string == "discarded", isOpen,
        model.sendingMessages.contains(where: { $0.content["text"].string == message.text })
          || model.queuedMessages.contains(where: { $0.id == message.id })
          || model.unansweredMessages.contains(where: { $0.id == message.id })
      {
        wrong.append("\(label) is still shown")
      }
      if end.string == "draft", !message.sentAgain, isOpen, !model.draft.contains(message.text) {
        wrong.append("\(label) is not in the composer")
      }
    }
    func requests(_ route: String) -> Int {
      log["requests"].array.filter { $0["route"].string == route }.count
    }
    for (name, count) in fields(expect["uploads"]) where fields(log["uploads"])[name] != count {
      wrong.append("\(name) uploaded \(fields(log["uploads"])[name]?.int ?? 0) times")
    }
    for (name, count) in fields(expect["uploadsAtMost"])
    where (fields(log["uploads"])[name]?.int ?? 0) > (count.int ?? 0) {
      wrong.append("\(name) uploaded more than \(count.int ?? 0) times")
    }
    // How many requests it took depends on where the app was killed (a request on its way may
    // or may not have arrived); the end state does not. Counts are held in the unkilled run.
    if !killed {
      for (route, count) in fields(expect["requestsExactly"]) where requests(route) != count.int {
        wrong.append("\(requests(route)) \(route) requests, expected \(count.int ?? 0)")
      }
      for (route, count) in fields(expect["requestsAtLeast"])
      where requests(route) < (count.int ?? 0) {
        wrong.append("\(requests(route)) \(route) requests, expected at least \(count.int ?? 0)")
      }
    }
    // Order per conversation, and the same bytes for the same id: the server's own checks.
    if !log["violations"].array.isEmpty { wrong.append("violations \(log["violations"])") }
    return wrong
  }
}
