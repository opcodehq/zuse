import Foundation
import Testing

@testable import ZuseProgress

private let now = Date(timeIntervalSince1970: 1_800_000_000)

private func chat(_ id: String, _ state: ProgressState, _ ago: TimeInterval = 0) -> ProgressChat {
  ProgressChat(id: id, state: state, since: now.addingTimeInterval(-ago))
}
private func update(_ chats: ProgressChat...) -> ProgressUpdate {
  ProgressUpdate(
    picture: ProgressPicture(
      chats: chats, working: chats.count { $0.state == .working },
      waiting: chats.count { $0.state == .waiting }), at: now)
}

@Test func workIsNotCalledRunningOnceTheNewsIsOld() {
  let running = update(chat("a", .working, 3600))
  #expect(running.shown(at: now) == .chats(running.picture, asOf: nil))
  let late = now.addingTimeInterval(ProgressUpdate.stale)
  #expect(running.shown(at: late) == .chats(running.picture, asOf: now))
  #expect(running.shown(at: now.addingTimeInterval(3600)) == .outdated)
  #expect(running.changes == [late, now.addingTimeInterval(3600)])
}

@Test func resultsLeaveOnTheirOwn() {
  let ended = update(chat("a", .done, 60), chat("b", .failed, 300))
  #expect(ended.changes == [300, 540].map(now.addingTimeInterval))
  guard case .chats(let left, nil) = ended.shown(at: now.addingTimeInterval(300)) else {
    Issue.record("The newer result left too")
    return
  }
  #expect(left.chats.map(\.id) == ["a"])
  #expect(ended.shown(at: now.addingTimeInterval(540)) == .nothing)
  #expect(update().shown(at: now) == .nothing)
}

@Test func theSummarySaysWhoNeedsYouFirst() {
  func summary(_ waiting: Int, _ working: Int) -> String {
    ProgressPicture(chats: [], working: working, waiting: waiting).summary
  }
  #expect(summary(0, 1) == "1 chat working")
  #expect(summary(0, 3) == "3 chats working")
  #expect(summary(1, 0) == "1 chat needs you")
  #expect(summary(1, 2) == "1 needs you, 2 working")
  #expect(summary(2, 1) == "2 need you, 1 working")
  #expect(update(chat("a", .done)).picture.summary == "Run finished")
  let many = ProgressPicture(chats: [chat("a", .waiting), chat("b", .done)], working: 4, waiting: 1)
  #expect(many.more == 4)
}

@Test func readsWhatTheServerSends() throws {
  let sent = """
    {"picture":{"chats":[{"id":"a","state":"working","since":1800000000000,"sealed":true,
    "title":"x","steps":"y","new":1,"run":{"began":1799999940000,"agent":"codex","doing":"painting",
    "steps":7,"done":4,"first":2,"added":248,"removed":31,"files":6,"new":1}}],
    "working":1,"waiting":0},"at":1800000000000,"buzz":"a"}
    """
  let read = try JSONDecoder().decode(ProgressUpdate.self, from: Data(sent.utf8))
  #expect(read.date == now)
  #expect(read.picture.chats[0].began == now)
  let run = read.picture.chats[0].run
  #expect(run?.start == now.addingTimeInterval(-60) && run?.doing == .working)
  #expect(run?.added == 248 && run?.removed == 31 && run?.files == 6)
  let nameless = read.withoutNames
  #expect(nameless.date == now && nameless.picture.working == 1)
  let named = nameless.picture.chats[0]
  #expect(named.title == nil && named.steps == nil && named.run == run)
  // A computer from before runs were counted.
  let old = #"{"id":"a","state":"working","since":1}"#
  #expect(try JSONDecoder().decode(ProgressChat.self, from: Data(old.utf8)).run == nil)
}

@Test func chatsWithoutRoomAreCounted() {
  let picture = ProgressPicture.sample(at: now)
  #expect(picture.more == 0)
  #expect(picture.first(2).chats.count == 2 && picture.first(2).more == 1)
}

@Test func aChatSaysHowFarItIsAndWhatItIsAt() {
  func words(_ state: ProgressState, _ run: ProgressRun?, _ steps: String? = nil) -> ProgressWords {
    ProgressWords(
      ProgressChat(id: "a", state: state, since: now, run: run, title: "Login", steps: steps), nil)
  }
  let run = ProgressRun(began: now, agent: "codex", doing: .editing, steps: 7, done: 4, first: 2)
  let going = words(.working, run, "Three\nFour\nFive\nSix")
  #expect(going.steps.map(\.place) == [.done, .done, .now, .ahead])
  #expect(going.line == "Five" && going.count == "4 of 7")
  #expect(going.spoken == "Login, 4 of 7 steps done, Five")
  #expect(words(.waiting, run, "Three\nFour\nFive").line == "Needs your answer")
  // Without names, or without a plan, it still says what the agent does.
  #expect(words(.working, run).line == "Editing files")
  let planless = words(.working, ProgressRun(began: now, agent: "codex", doing: .running))
  #expect(planless.count == nil && planless.line == "Running a command")
  #expect(words(.working, nil).line == "Working")
}

@Test func anUpdateThatWasOvertakenIsNotKept() throws {
  let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
  defer { try? FileManager.default.removeItem(at: directory) }
  let store = ProgressStore(directory: directory)
  #expect(store.load() == nil)
  let ended = update()
  #expect(try store.keep(ended))
  let before = ProgressUpdate(
    picture: update(chat("a", .working)).picture, at: now.addingTimeInterval(-1))
  #expect(try !store.keep(before))
  #expect(store.load() == ended)
  store.erase()
  #expect(store.load() == nil)
}

@Test func linksNameTheirChat() {
  let (working, waiting) = (chat("s_1:a-b", .working).link, chat("s_1:a-b", .waiting).link)
  #expect(ChatLink.chat(in: working) == "s_1:a-b" && !ChatLink.waits(in: working))
  #expect(ChatLink.chat(in: waiting) == "s_1:a-b" && ChatLink.waits(in: waiting))
  #expect(ChatLink.chat(in: URL(string: "zuse://share")!) == nil)
  #expect(ChatLink.chat(in: URL(string: "https://chat/a")!) == nil)
}

/// The same bytes as in `zuse_protocol::phone_progress`.
@Test func opensATitleAComputerClosed() {
  let key = ProgressKey(encoded: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=")!
  let sealed =
    "AAECAwQFBgcICQoLAWuuO7GNpzvhLvDi38kIDOSzCIWJ6ghaoawKdEUmCdv0Fg=="
  func title(_ id: String, _ key: ProgressKey?) -> String {
    ProgressWords(
      ProgressChat(id: id, state: .working, since: now, sealed: true, title: sealed), key
    ).title
  }
  #expect(title("chat", key) == "Fix the login page")
  #expect(title("another", key) == "Chat")
  #expect(title("chat", ProgressKey()) == "Chat")
  #expect(title("chat", nil) == "Chat")
}
