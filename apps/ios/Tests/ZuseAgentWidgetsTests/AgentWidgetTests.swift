import Foundation
import Testing

@testable import ZuseAgentWidgets

private func json(
  _ id: String = "widget-1", title: String = "Pull requests", at: Int64 = 1,
  items: String = #"[{"type":"text","text":"3 open"}]"#
) -> Data {
  Data(
    #"{"id":"\#(id)","title":"\#(title)","chatId":"chat","updatedAt":\#(at),"items":\#(items)}"#
      .utf8)
}
private func widget(_ items: String) throws -> AgentWidget {
  try JSONDecoder().decode(AgentWidget.self, from: json(items: items))
}
private func store() throws -> AgentWidgetStore {
  let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
  try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
  return AgentWidgetStore(directory: folder)
}

@Test func everyKindOfItemIsRead() throws {
  let items = try widget(
    """
    [{"type":"text","text":"Ships on Friday","style":"title"},
     {"type":"row","items":[{"type":"number","value":"3","label":"Open","tone":"bad"}]},
     {"type":"gauge","label":"Tests","value":0.756},
     {"type":"list","items":[{"text":"Fix the login page","done":false,"link":"https://example.com/1"}]},
     {"type":"button","label":"Ask"}]
    """
  ).items
  #expect(
    items == [
      .text("Ships on Friday", .title, .neutral),
      .row([.number(value: "3", label: "Open", .bad)]),
      .gauge(label: "Tests", value: 0.756, text: "76%", .neutral),
      .list([
        .init(
          text: "Fix the login page", detail: nil, done: false,
          link: URL(string: "https://example.com/1"), tone: .neutral)
      ]),
      .button(label: "Ask", link: nil),
    ])
}

@Test func whatANewerZuseAddedIsLeftOut() throws {
  let items = try widget(
    """
    [{"type":"map"},{"type":"text","text":"Known","tone":"sparkling","style":"huge"},
     {"type":"button","label":"Go","link":"tel:112"}]
    """
  ).items
  #expect(items == [.text("Known", .body, .neutral), .button(label: "Go", link: nil)])
}

@Test func aCardIsReadFromItsBlock() throws {
  let quoted = String(decoding: try JSONEncoder().encode(String(decoding: json(), as: UTF8.self)), as: UTF8.self)
  #expect(AgentWidget.card(in: "root = PhoneWidget(\(quoted))") == json())
  #expect(AgentWidget.card(in: #"root = Stat("Open", "3")"#) == nil)
}

@Test func aComputersListReplacesItsOldOne() throws {
  let store = try store()
  try store.replace("laptop", with: [json("a", at: 1), json("b", at: 2)])
  try store.replace("desktop", with: [json("c", at: 3)])
  #expect(store.all().map(\.id) == ["c", "b", "a"])
  try store.replace("laptop", with: [json("a", title: "Renamed", at: 4)])
  #expect(store.all().map(\.id) == ["a", "c"])
  #expect(store.widget("a")?.title == "Renamed")
  try store.forget { $0 == "laptop" }
  #expect(store.all().map(\.id) == ["c"])
}

@Test func aCloudWidgetIsKeptOnceAddedAndThenFollowsItsChat() throws {
  let store = try store()
  try store.update(json("a", at: 1))
  #expect(store.all().isEmpty)
  try store.replace("laptop", with: [json("b", at: 9)])
  try store.choose(json("a", at: 1), from: AgentWidgetStore.cloud)
  #expect(store.chosen()?.id == "a")
  try store.update(json("a", title: "Newer", at: 3))
  try store.update(json("a", title: "An old card further up", at: 2))
  #expect(store.widget("a")?.title == "Newer")
  #expect(store.source(of: "a") == AgentWidgetStore.cloud)
  try store.choose("b")
  #expect(store.chosen()?.id == "b")
  try store.choose("a")
  try store.remove("a")
  #expect(store.chosen()?.id == "b")
}

@Test func onlyLinksOfAKnownWidgetOpen() throws {
  let store = try store()
  let list = #"[{"type":"list","items":[{"text":"One","link":"https://example.com/a?b=c&d=e#f"}]}]"#
  try store.replace("laptop", with: [json("a", items: list)])
  let widget = try #require(store.widget("a"))
  let link = try #require(widget.links.first)
  let url = AgentWidgetLink.url(link, on: widget)
  #expect(AgentWidgetLink.target(of: url, in: store) == link)
  let other = AgentWidgetLink.url(URL(string: "https://example.org")!, on: widget)
  #expect(AgentWidgetLink.target(of: other, in: store) == nil)
  try store.remove("a")
  #expect(AgentWidgetLink.target(of: url, in: store) == nil)
}
