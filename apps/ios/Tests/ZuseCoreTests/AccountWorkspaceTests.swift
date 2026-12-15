import Foundation
import Testing

@testable import ZuseCore

@Test func workspaceChoiceKeepsThePickThenPersonalThenTheFirst() {
  let acme = AccountWorkspace(id: "org_acme", name: "Acme", role: "admin")
  let beta = AccountWorkspace(id: "org_beta", name: "Beta", role: "member")
  let books = AccountWorkspace(id: "org_books", name: "Books", role: "billing")
  #expect(AccountWorkspace.choose(from: [.personal, acme, beta], saved: "org_beta") == beta)
  #expect(AccountWorkspace.choose(from: [acme, .personal], saved: nil) == .personal)
  // The personal space is no longer listed once it has moved into a workspace.
  #expect(AccountWorkspace.choose(from: [books, acme], saved: "personal") == acme)
  #expect(AccountWorkspace.choose(from: [beta], saved: "org_gone") == beta)
  #expect(AccountWorkspace.choose(from: [books], saved: "org_books") == .personal)
  #expect(AccountWorkspace.choose(from: [], saved: nil) == .personal)
}

@Test func workspaceIdentityKeepsWhatWasSavedForThePersonalSpace() {
  let account = "https://api.test|user_1|personal"
  #expect(AccountWorkspace.identity(account: account, workspace: .personal) == account)
  #expect(
    AccountWorkspace.identity(account: account, workspace: AccountWorkspace(id: "org_acme"))
      == "https://api.test|user_1|org_acme")
}

@Test func workspaceTitlesNameThePersonalSpaceAfterTheAccount() {
  #expect(AccountWorkspace.personal.title(accountName: "Ada") == "Ada")
  #expect(AccountWorkspace.personal.title(accountName: nil) == "Personal")
  #expect(AccountWorkspace(id: "org", name: " Acme ").title(accountName: "Ada") == "Acme")
  #expect(AccountWorkspace(id: "org").title(accountName: "Ada") == "Workspace")
}

@Test func sharedChatsLimitWhatTheListOffers() throws {
  func chat(_ sharing: String, state: String = "ready") throws -> CloudChat {
    let row = try JSONDecoder().decode(
      JSONValue.self,
      from: Data(
        #"{"workspaceId":"w","projectId":"p","chatId":"c","initialSessionId":"s","state":"\#(state)","sharing":\#(sharing)}"#
          .utf8))
    return try #require(try CloudClient.chats([row], projects: nil, scope: .all).first)
  }
  let view = try chat(#"{"yourPermission":"view","creatorDisplayName":"Ada","canManage":false}"#)
  #expect(view.availableActions.isEmpty)
  #expect(view.viewOnlyNote == "View only. Ada shared this chat with you.")
  let edit = try chat(#"{"yourPermission":"edit","creatorDisplayName":null,"canManage":false}"#)
  #expect(edit.availableActions == [.pause])
  #expect(edit.viewOnlyNote == nil)
  let restored = try chat(#"{"yourPermission":"edit","canManage":false}"#, state: "archived")
  #expect(restored.availableActions.isEmpty)
  let own = try chat(#"{"yourPermission":"edit","canManage":true}"#)
  #expect(own.availableActions == [.pause, .archive])
  // Older servers send nothing, and an unknown shape doesn't hide the list.
  #expect(try chat("null").availableActions == [.pause, .archive])
  #expect(try chat(#"{"audience":7}"#).sharing == nil)
}
