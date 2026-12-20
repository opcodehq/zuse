import SwiftUI
import ZuseCore

/// What a chat's ··· sheet acts on.
enum ChatActionsTarget: Identifiable {
  case intern(String)
  case chat(SessionRow)
  var id: String {
    switch self {
    case .intern(let id): return "intern:" + id
    case .chat(let session): return "chat:" + session.id
    }
  }
}

/// The chat header's ··· sheet. An Intern's conversation offers its profile and the Intern's
/// controls; an ordinary chat offers its changes, its title and archiving.
struct ChatActionsSheet: View {
  let workspace: WorkspaceModel
  let target: ChatActionsTarget
  let openProfile: () -> Void
  let showChanges: () -> Void
  /// Zooms out to every pane beside the chat.
  let showPanes: () -> Void
  /// Adds a session to the chat.
  let newSession: () -> Void
  /// The chat or Intern left the screen (archived or deleted).
  let left: () -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var confirmation: Confirmation?
  /// The chat's access level, loaded from the host; nil until known or when unsupported.
  @State private var accessLevel: String?
  private var store: InternStore { workspace.interns }

  enum Confirmation: Identifiable {
    case fresh, archive, delete
    var id: Self { self }
  }

  var body: some View {
    NavigationStack {
      List {
        switch target {
        case .intern(let id):
          if let intern = store.intern(id) { internActions(intern) }
        case .chat(let session):
          chatActions(session)
        }
      }
      .settingsList()
      .navigationTitle(title).compactNavigationTitle()
      .task(id: target.id) {
        if case .chat(let session) = target {
          accessLevel = await workspace.currentAccess(for: session)
        }
      }
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { SheetCloseButton { dismiss() } }
      }
      .confirmationDialog(
        confirmationTitle, isPresented: confirmationPresented, titleVisibility: .visible,
        presenting: confirmation
      ) { action in
        Button(confirmationButton(action), role: action == .fresh ? nil : .destructive) {
          perform(action)
        }
      } message: { action in
        Text(confirmationMessage(action))
      }
    }
    .presentationDetents([.height(height), .large])
    .nativeSheetSize(width: 400, height: height)
  }

  private var height: CGFloat {
    if case .intern = target { return 430 }
    return accessLevel == nil ? 280 : 470
  }

  private var title: String {
    switch target {
    case .intern(let id): return store.intern(id)?.config.name ?? "Intern"
    case .chat(let session): return session.title.isEmpty ? "Chat" : session.title
    }
  }

  @ViewBuilder private func internActions(_ intern: Intern) -> some View {
    let busy = store.busy[intern.id] != nil
    Section {
      panesButton
      Button {
        dismiss()
        openProfile()
      } label: {
        ActionRow(title: "Intern profile", icon: "person", chevron: true) {
          if intern.needsYouCount > 0 { InternNeedsYouBadge(count: intern.needsYouCount) }
        }
      }
      .accessibilityIdentifier("chat-actions-profile")
    }
    Section {
      if intern.status == .active || intern.status == .paused {
        let pausing = intern.status == .active
        Button {
          Task {
            await store.perform(
              .setStatus(pausing ? .paused : .active), on: intern,
              label: pausing ? "Pause" : "Resume")
          }
        } label: {
          ActionRow(title: pausing ? "Pause" : "Resume", icon: pausing ? "pause" : "play")
        }
        .disabled(busy)
      }
      Button {
        confirmation = .fresh
      } label: {
        ActionRow(title: "Fresh conversation", icon: "arrow.counterclockwise")
      }
      .disabled(busy)
    }
    Section {
      if intern.status != .archived {
        Button {
          confirmation = .archive
        } label: {
          ActionRow(title: "Archive", icon: "archivebox")
        }
        .disabled(busy)
      }
      Button {
        confirmation = .delete
      } label: {
        ActionRow(title: "Delete", icon: "trash", destructive: true)
      }
      .disabled(busy)
    }
  }

  private var panesButton: some View {
    Button {
      dismiss()
      showPanes()
    } label: {
      ActionRow(title: "All panes", icon: "square.grid.2x2", chevron: true)
    }
    .accessibilityIdentifier("chat-actions-panes")
  }
  @ViewBuilder private func chatActions(_ session: SessionRow) -> some View {
    Section {
      Button {
        dismiss()
        newSession()
      } label: {
        ActionRow(title: "New session", icon: "plus")
      }
      .disabled(workspace.connectionState != "Connected")
      .accessibilityIdentifier("chat-actions-new-session")
      panesButton
      Button {
        dismiss()
        showChanges()
      } label: {
        ActionRow(title: "Changes", icon: "plusminus", chevron: true)
      }
      .disabled(workspace.connectionState != "Connected")
      Button {
        NativePlatform.copy(session.title)
        dismiss()
      } label: {
        ActionRow(title: "Copy title", icon: "doc.on.doc")
      }
    }
    if let accessLevel {
      Section {
        ForEach(AccessLevel.choices(for: session.providerId), id: \.self) { level in
          Button {
            self.accessLevel = level
            Task { await workspace.setAccess(level, for: session) }
          } label: {
            ActionRow(
              title: AccessLevel.label(level), icon: AccessLevel.icon(level),
              chevron: false
            ) {
              if level == accessLevel {
                Image(systemName: "checkmark").font(.system(size: 14, weight: .semibold))
                  .foregroundStyle(AppTheme.accent)
              }
            }
          }
          .disabled(workspace.connectionState != "Connected")
        }
      } header: {
        Text("Permissions")
      } footer: {
        Text("How the agent acts on changes. New messages run under the level you choose.")
      }
      .accessibilityIdentifier("chat-actions-permissions")
    }
    Section {
      Button {
        Task {
          if await workspace.archiveChat(session) {
            dismiss()
            left()
          }
        }
      } label: {
        ActionRow(title: "Archive", icon: "archivebox")
      }
      .disabled(workspace.restoringChats.contains(session.id))
    }
  }

  private var intern: Intern? {
    if case .intern(let id) = target { return store.intern(id) }
    return nil
  }
  private var confirmationPresented: Binding<Bool> {
    Binding(get: { confirmation != nil }, set: { if !$0 { confirmation = nil } })
  }
  private var confirmationTitle: String {
    let name = intern?.config.name ?? "Intern"
    switch confirmation {
    case .fresh: return "Start a fresh conversation?"
    case .archive: return "Archive \(name)?"
    case .delete: return "Delete \(name)?"
    case nil: return ""
    }
  }
  private func confirmationButton(_ action: Confirmation) -> String {
    switch action {
    case .fresh: return "Start fresh"
    case .archive: return "Archive Intern and threads"
    case .delete: return "Delete Intern"
    }
  }
  private func confirmationMessage(_ action: Confirmation) -> String {
    let name = intern?.config.name ?? "The Intern"
    switch action {
    case .fresh:
      return
        "\(name) keeps its threads, documents and decisions. This conversation moves to Earlier conversations."
    case .archive: return "Its threads are archived too. You can resume the Intern later."
    case .delete: return "Its threads and documents are kept."
    }
  }
  private func perform(_ action: Confirmation) {
    guard let intern else { return }
    Task {
      switch action {
      case .fresh:
        if await store.perform(.freshConversation, on: intern, label: "Fresh conversation") {
          dismiss()
        }
      case .archive:
        if await store.perform(.setStatus(.archived), on: intern, label: "Archive") {
          dismiss()
        }
      case .delete:
        if await store.perform(.delete, on: intern, label: "Delete") {
          dismiss()
          left()
        }
      }
    }
  }
}

/// A row in an actions sheet.
private struct ActionRow<Trailing: View>: View {
  let title: String
  let icon: String
  var destructive = false
  var chevron = false
  @ViewBuilder var trailing: Trailing
  var body: some View {
    HStack(spacing: 14) {
      Image(systemName: icon).font(.system(size: 16))
        .foregroundStyle(destructive ? Color.red : Color.primary.opacity(0.8)).frame(width: 22)
      Text(title).foregroundStyle(destructive ? Color.red : Color.primary)
      Spacer(minLength: 8)
      trailing
      if chevron {
        Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold))
          .foregroundStyle(.tertiary)
      }
    }
    .contentShape(Rectangle())
  }
}

extension ActionRow where Trailing == EmptyView {
  init(title: String, icon: String, destructive: Bool = false, chevron: Bool = false) {
    self.init(title: title, icon: icon, destructive: destructive, chevron: chevron) {
      EmptyView()
    }
  }
}
