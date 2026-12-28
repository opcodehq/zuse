import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import ZuseCore
import ZuseShare

/// Asks which chat a share is for, and puts what was shared into the chats that open.
struct SharingHost: ViewModifier {
  let workspace: WorkspaceModel
  let openChat: (Sharing.Chat) -> Void
  let openNewChat: () -> Void
  let connect: () -> Void
  /// Puts away what is on screen, so the question can be asked.
  let clearScreen: () -> Void
  private var sharing: Sharing { workspace.sharing }
  private var draft: NewChatDraft { .shared }

  func body(content: Content) -> some View {
    content
      .sheet(item: asking) { share in
        SharePicker(workspace: workspace, share: share) { chat in
          if let chat {
            sharing.choose(share, for: chat)
            openChat(chat)
          } else {
            sharing.chooseNewChat(share)
            openNewChat()
          }
        } connect: {
          sharing.askLater(share)
          connect()
        }
      }
      .onChange(of: sharing.asking?.id) { if sharing.asking != nil { clearScreen() } }
      .onChange(of: sharing.nextID, initial: true) { sharing.deliver() }
      .onChange(of: draft.text.isEmpty && draft.files.isEmpty) { _, empty in
        if empty { sharing.newChatDone() }
      }
  }
  private var asking: Binding<Share?> {
    Binding(
      get: { sharing.asking },
      // Swiped away without a choice. A choice has already moved the share on.
      set: { if $0 == nil, let share = sharing.asking { sharing.askLater(share) } })
  }
}

private struct SharePicker: View {
  let workspace: WorkspaceModel
  let share: Share
  /// Nil picks a new chat.
  let pick: (Sharing.Chat?) -> Void
  let connect: () -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var search = ""
  /// More recent chats than this get a search field; the list itself stops at `listed`.
  private static let searchable = 6
  private static let listed = 30

  var body: some View {
    let chats = workspace.sharing.chats
    NavigationStack {
      List {
        SharedContent(share: share) { workspace.sharing.url(of: $0, in: share) }
        if unconfigured {
          Section {
            Button(action: connect) {
              SettingsRow(title: "Connect a computer or sign in", icon: "desktopcomputer")
            }
          } footer: {
            Text("What you shared stays here until you can pick a chat.")
          }
        } else {
          Section {
            Button {
              pick(nil)
            } label: {
              SettingsRow(title: "New chat", icon: "square.and.pencil")
            }
            .accessibilityIdentifier("share-new-chat")
          }
          chatRows(chats)
        }
        Section {
          Button(role: .destructive) {
            workspace.sharing.discard(share)
          } label: {
            SettingsRow(title: "Discard", icon: "trash", destructive: true)
          }
          .accessibilityIdentifier("share-discard")
        }
      }
      .buttonStyle(.plain).settingsList()
      .searchable(if: chats.count > Self.searchable, text: $search, prompt: "Search chats")
      .navigationTitle("Add to a chat").compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { SheetCloseButton { dismiss() } }
      }
    }
    .nativeSheetSize()
    .presentationDragIndicator(.visible)
  }
  /// There is nowhere to have a chat yet.
  private var unconfigured: Bool {
    !workspace.account.signedIn && workspace.savedConnections.isEmpty
      && workspace.listedSessions.isEmpty
  }
  @ViewBuilder private func chatRows(_ chats: [Sharing.Chat]) -> some View {
    let found = Set(ChatList.recent(chats.map(\.row), query: search).map(\.id))
    let shown = chats.filter { found.contains($0.id) }.prefix(Self.listed)
    if !shown.isEmpty {
      Section(search.isEmpty ? "Recent chats" : "Chats") {
        ForEach(shown) { chat in
          Button {
            pick(chat)
          } label: {
            SettingsRow(
              title: chat.row.title,
              subtitle: [chat.row.projectName, chat.row.isCloud ? "Zuse Cloud" : nil]
                .compactMap { $0 }.joined(separator: " · "),
              icon: chat.row.isCloud ? "cloud" : "desktopcomputer", value: chat.row.trailing(),
              subtitleLines: 1)
          }
        }
      }
    } else if !search.isEmpty {
      Text("Nothing matches “\(search.trimmingCharacters(in: .whitespaces))”.")
        .foregroundStyle(.secondary)
    }
  }
}

extension View {
  @ViewBuilder fileprivate func searchable(
    if shown: Bool, text: Binding<String>, prompt: LocalizedStringKey
  ) -> some View {
    if shown { searchable(text: text, prompt: prompt) } else { self }
  }
}

/// What was shared: the start of the text, and each file with its size or why it isn't here.
private struct SharedContent: View {
  let share: Share
  let url: (SharedFile) -> URL
  private static let previewed = 4
  var body: some View {
    Section {
      if !share.text.isEmpty { Text(share.text).font(.subheadline).lineLimit(4) }
      ForEach(share.files.prefix(Self.previewed)) { SharedFileRow(file: $0, url: url($0)) }
      if share.files.count > Self.previewed {
        Text("And \(share.files.count - Self.previewed) more")
          .font(.subheadline).foregroundStyle(.secondary)
      }
    }
  }
}

private struct SharedFileRow: View {
  let file: SharedFile
  let url: URL
  @State private var picture: CGImage?
  private var isImage: Bool { UTType(file.type)?.conforms(to: .image) == true }
  var body: some View {
    HStack(spacing: 12) {
      Group {
        if let picture {
          Image(decorative: picture, scale: 1).resizable().scaledToFill()
        } else {
          Image(systemName: isImage ? "photo" : "doc").font(.system(size: 16))
            .foregroundStyle(.secondary)
        }
      }
      .frame(width: 40, height: 40).background(Color.primary.opacity(0.07))
      .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
      VStack(alignment: .leading, spacing: 1) {
        Text(file.name).font(.subheadline).lineLimit(1).truncationMode(.middle)
        Text(file.problem ?? Int64(file.bytes ?? 0).formatted(.byteCount(style: .file)))
          .font(.footnote)
          .foregroundStyle(file.problem == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.red))
      }
    }
    .accessibilityElement(children: .combine)
    .task(id: url) { if isImage, file.ready { picture = await Self.thumbnail(url) } }
  }
  /// A picture small enough to show, read without holding the whole of it.
  nonisolated private static func thumbnail(_ url: URL) async -> CGImage? {
    guard let source = CGImageSourceCreateWithURL(url as CFURL, nil) else { return nil }
    return CGImageSourceCreateThumbnailAtIndex(
      source, 0,
      [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true, kCGImageSourceThumbnailMaxPixelSize: 160,
      ] as CFDictionary)
  }
}

/// On the Chats list: shares that were put off, or wait for their chat to open.
struct ShareBanner: View {
  let sharing: Sharing
  var body: some View {
    let count = sharing.waiting.count
    if count > 0 {
      HStack(spacing: 10) {
        Image(systemName: "square.and.arrow.down").foregroundStyle(.secondary)
        Text(
          count == 1
            ? "Something you shared is waiting for a chat"
            : "\(count) things you shared are waiting for a chat"
        )
        .font(.subheadline).fixedSize(horizontal: false, vertical: true)
        Spacer(minLength: 4)
        Button("Choose") { sharing.askAgain() }.font(.subheadline.weight(.medium))
          .buttonStyle(.borderless).tint(AppTheme.accent)
          .accessibilityIdentifier("share-choose")
      }
      .padding(12).frame(maxWidth: .infinity, alignment: .leading)
      .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
      .chatsRow(minHeight: 0).padding(.vertical, 4)
    }
  }
}

/// Shared files the open chat's message waits for, above its text.
struct WaitingFiles: View {
  let workspace: WorkspaceModel
  private var sharing: Sharing { workspace.sharing }
  var body: some View {
    let waiting = sharing.here
    if !waiting.isEmpty {
      VStack(spacing: 6) { ForEach(waiting) { row($0) } }
        .padding(.horizontal, 12).padding(.top, 10)
        .accessibilityIdentifier("waiting-files")
    }
  }
  private func row(_ waiting: Sharing.Waiting) -> some View {
    let part = sharing.sending.flatMap { $0.file == waiting.id ? $0.part : nil }
    let problem = waiting.file.problem
    return HStack(spacing: 8) {
      if problem != nil {
        Image(systemName: "exclamationmark.triangle").foregroundStyle(.red)
      } else if let part {
        ProgressView(value: part).progressViewStyle(.circular).controlSize(.mini)
      } else {
        Image(systemName: "clock").foregroundStyle(.secondary)
      }
      VStack(alignment: .leading, spacing: 1) {
        Text(waiting.file.name).fontWeight(.medium).lineLimit(1).truncationMode(.middle)
        Text(problem ?? status(part)).font(.caption2)
          .foregroundStyle(problem == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.red))
      }
      .accessibilityElement(children: .combine)
      Spacer(minLength: 4)
      if problem != nil, waiting.file.ready {
        Button("Retry") { sharing.retry(waiting) }.fontWeight(.medium).tint(AppTheme.accent)
      }
      Button("Remove \(waiting.file.name)", systemImage: "xmark") { sharing.remove(waiting) }
        .labelStyle(.iconOnly).foregroundStyle(.secondary).disabled(part != nil)
    }
    .font(.caption).buttonStyle(.borderless)
    .padding(.horizontal, 10).padding(.vertical, 7)
    .background(.quaternary, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
  }
  private func status(_ part: Double?) -> String {
    if let part { return "Adding · \(Int(part * 100))%" }
    if workspace.connectionState == "Connected" { return "Next" }
    return workspace.isCloudChat ? "Waiting for Zuse Cloud" : "Waiting for your computer"
  }
}
