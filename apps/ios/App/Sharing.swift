import SwiftUI
import UniformTypeIdentifiers
import ZuseCore
import ZuseShare

/// Brings what other apps shared into messages. A share waits here until someone picks its chat,
/// then until that chat is open and can take it: the text at once, the files when its computer
/// answers. Nothing is sent from here.
@MainActor @Observable final class Sharing {
  /// A file on its way into the open chat's message.
  struct Waiting: Identifiable {
    let share: Share
    let file: SharedFile
    var id: String { file.id }
  }
  /// A chat a share can go into.
  struct Chat: Identifiable {
    enum Place {
      case computer(SessionRow)
      case cloud(CloudChat)
    }
    let row: ChatListRow
    let place: Place
    var id: String { row.id }
    /// The id its session has while it is open.
    var sessionID: String {
      switch place {
      case .computer(let session): return session.id
      case .cloud(let chat): return chat.sessionID
      }
    }
  }
  private enum Next {
    case text(Share)
    case file(Waiting)
    var id: String {
      switch self {
      case .text(let share): return share.id
      case .file(let waiting): return waiting.id
      }
    }
  }

  private let inbox: ShareInbox
  private unowned let workspace: WorkspaceModel
  private var shares: [Share] = []
  /// Put off this time; they stay on the Chats list.
  private var later = Set<String>()
  /// The file being sent to the chat's computer, and how much of it is there.
  private(set) var sending: (file: String, part: Double)?
  private var delivering = false
  @ObservationIgnored private var watching: Task<Void, Never>?

  init(_ workspace: WorkspaceModel, inbox: ShareInbox = Sharing.place) {
    self.workspace = workspace
    self.inbox = inbox
    // The new chat they were in ended with the app.
    for share in self.inbox.shares() where share.target == Share.newChat {
      try? self.inbox.update(share.id) { $0.target = nil }
    }
    refresh()
  }

  /// The Mac, and builds without the app group, have a folder of their own that stays empty.
  static var place: ShareInbox {
    #if DEBUG && os(iOS)
      if let sample = SharePreview.inbox { return sample }
    #endif
    #if os(iOS)
      if let shared = ShareInbox.shared { return shared }
    #endif
    return ShareInbox(directory: URL.applicationSupportDirectory.appending(path: "Shares"))
  }

  // MARK: What there is

  /// The share to ask about now.
  var asking: Share? {
    shares.first { $0.target == nil && !$0.arriving && !later.contains($0.id) }
  }
  /// Shares put off, or picked for a chat that hasn't been open long enough to take them.
  var waiting: [Share] {
    let open = workspace.selectedSession?.id
    let asked = asking?.id
    return shares.filter { share in
      !share.arriving && share.id != asked && share.target != Share.newChat
        && (share.target == nil || share.target != open)
    }
  }
  /// The open chat's message waits for these.
  var here: [Waiting] {
    guard let open = workspace.selectedSession?.id else { return [] }
    return shares.filter { $0.target == open }.flatMap { share in
      share.files.map { Waiting(share: share, file: $0) }
    }
  }
  /// Chats that can take something, latest first.
  var chats: [Chat] {
    let sessions = Dictionary(
      workspace.listedSessions.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
    let cloud = Dictionary(
      workspace.cloudChats.map { (ChatList.row(cloud: $0).id, $0) },
      uniquingKeysWith: { first, _ in first })
    return ChatList.recent(workspace.homeRows).compactMap { row in
      if let chat = cloud[row.id] {
        return chat.isViewOnly ? nil : Chat(row: row, place: .cloud(chat))
      }
      return sessions[row.chatID].map { Chat(row: row, place: .computer($0)) }
    }
  }
  func url(of file: SharedFile, in share: Share) -> URL { inbox.url(of: file, in: share) }

  // MARK: What people do

  /// Looks for what the share extension left, and again until all of it is here.
  func refresh() {
    show(inbox.shares())
    guard watching == nil, shares.contains(where: \.arriving) else { return }
    watching = Task {
      while !Task.isCancelled, shares.contains(where: \.arriving) {
        try? await Task.sleep(for: .milliseconds(400))
        show(inbox.shares())
      }
      watching = nil
    }
  }
  func askLater(_ share: Share) { later.insert(share.id) }
  func askAgain() {
    guard let share = waiting.first else { return }
    later.remove(share.id)
    change(share.id) { $0.target = nil }
  }
  func discard(_ share: Share) {
    inbox.remove(share.id)
    show(inbox.shares())
  }
  /// Aims a share at a chat's message. It goes in once that chat is open.
  func choose(_ share: Share, for chat: Chat) { aim(share, at: chat.sessionID) }
  /// Puts a share into the new chat's message, and keeps it until that is sent or emptied.
  func chooseNewChat(_ share: Share) {
    aim(share, at: Share.newChat)
    let draft = NewChatDraft.shared
    draft.text = SharedText.append(share.text, to: draft.text)
    let files = share.files.filter(\.ready)
    guard !files.isEmpty else { return }
    draft.add { [inbox] in
      var added: [ComposerFile] = []
      var failure: (any Error)?
      for file in files {
        do {
          added.append(
            try await ComposerFile.load(
              inbox.url(of: file, in: share), name: file.name, type: UTType(file.type)))
        } catch { failure = error }
      }
      if let failure {
        guard !added.isEmpty else { throw failure }
        draft.problem = failure.localizedDescription
      }
      return added
    }
  }
  /// The new chat's message was sent or emptied.
  func newChatDone() {
    guard !NewChatDraft.shared.addingFiles else { return }
    for share in shares where share.target == Share.newChat { inbox.remove(share.id) }
    show(inbox.shares())
  }
  func retry(_ waiting: Waiting) { note(nil, on: waiting) }
  func remove(_ waiting: Waiting) {
    change(waiting.share.id) { $0.files.removeAll { $0.id == waiting.id } }
  }
  /// What was aimed at the account's chats leaves with it. What has no chat yet still waits.
  func signedOut() {
    for share in shares where share.target != nil { inbox.remove(share.id) }
    show(inbox.shares())
  }

  // MARK: Into the open chat

  /// Changes when there is something new to deliver.
  var nextID: String? { next?.id }
  /// What the open chat can take now.
  private var next: Next? {
    guard let open = workspace.selectedSession?.id, workspace.composerEditable else { return nil }
    let aimed = shares.filter { $0.target == open }
    if let share = aimed.first(where: { !$0.text.isEmpty }) { return .text(share) }
    guard workspace.connectionState == "Connected", workspace.rpc != nil, !workspace.uploading,
      !workspace.importingAttachment
    else { return nil }
    return here.first { $0.file.ready && $0.file.problem == nil }.map { .file($0) }
  }
  /// Delivers one thing after another until the chat can take no more.
  func deliver() {
    guard !delivering, next != nil else { return }
    delivering = true
    Task {
      defer { delivering = false }
      while let next {
        switch next {
        case .text(let share): await deliver(share.text, of: share)
        case .file(let waiting): await deliver(waiting)
        }
      }
    }
  }
  private func deliver(_ text: String, of share: Share) async {
    do {
      if try await workspace.addToDraft(text) { change(share.id) { $0.text = "" } }
    } catch {
      workspace.error = error.localizedDescription
      // It is in the message box, only not saved there yet.
      change(share.id) { $0.text = "" }
    }
  }
  private func deliver(_ waiting: Waiting) async {
    sending = (waiting.id, 0)
    defer { sending = nil }
    do {
      let file = try await ComposerFile.load(
        inbox.url(of: waiting.file, in: waiting.share), name: waiting.file.name,
        type: UTType(waiting.file.type))
      if try await workspace.upload(file, progress: { self.sending = (waiting.id, $0) }) {
        remove(waiting)
      } else {
        try await Task.sleep(for: .milliseconds(500))
      }
    } catch {
      // A dropped connection takes a moment to show, and is no fault of the file: it goes on later.
      try? await Task.sleep(for: .seconds(1))
      if workspace.connectionState == "Connected" { note(error.localizedDescription, on: waiting) }
    }
  }

  // MARK: Records

  private func aim(_ share: Share, at target: String) {
    change(share.id) { kept in
      kept.target = target
      // The question just said they didn't arrive.
      kept.files.removeAll { !$0.ready }
    }
  }
  private func note(_ problem: String?, on waiting: Waiting) {
    change(waiting.share.id) { share in
      for index in share.files.indices where share.files[index].id == waiting.id {
        share.files[index].problem = problem
      }
    }
  }
  private func change(_ id: String, _ edit: (inout Share) -> Void) {
    do { try inbox.update(id, edit) } catch { workspace.error = error.localizedDescription }
    show(inbox.shares())
  }
  private func show(_ fresh: [Share]) { if fresh != shares { shares = fresh } }
}
