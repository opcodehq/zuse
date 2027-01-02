import SwiftUI
import ZuseCore

struct RepositoryChoice: Identifiable, Equatable {
  let id: String
  let title: String
  let repository: String?

  static func projects(_ rows: [ProjectRow]) -> [RepositoryChoice] {
    let labels = RepositoryNames.labels(
      rows.map {
        .init(
          name: $0.id == CanonicalWorkspace.projectless ? "No project" : $0.name,
          repository: $0.remoteRepository ?? $0.repositoryId, path: $0.path)
      })
    return zip(rows, labels).map {
      .init(id: $0.id, title: $1, repository: $0.remoteRepository ?? $0.repositoryId)
    }
  }
  static func cloud(_ rows: [CloudProject]) -> [RepositoryChoice] {
    let labels = RepositoryNames.labels(
      rows.map {
        .init(name: $0.displayName, repository: $0.repositoryIdentity ?? $0.repositoryUrl)
      }
    )
    return zip(rows, labels).map {
      .init(id: $0.projectId, title: $1, repository: $0.repositoryIdentity ?? $0.repositoryUrl)
    }
  }
}

/// The chip naming a new chat's repository; it opens the list to choose another.
struct RepositoryChip: View {
  let title: String
  let choices: [RepositoryChoice]
  let selected: String
  let placeholder: String
  let draft: NewChatDraft
  var body: some View {
    let choice = choices.first { $0.id == selected }
    Button {
      draft.sheet = .repository
    } label: {
      SetupChip(title: choice?.title ?? placeholder) {
        ProjectAvatar(
          url: RepositorySpelling.avatarURL(choice?.repository), cloud: false, size: 18)
      }
    }
    .buttonStyle(.plain).layoutPriority(1)
    .accessibilityIdentifier("new-chat-repository")
    .accessibilityLabel("\(title): " + (choice?.title ?? placeholder))
  }
}

struct RepositorySheet<Add: View>: View {
  let title: String
  let choices: [RepositoryChoice]
  let selected: String
  let select: (String) -> Void
  @ViewBuilder let add: () -> Add
  @Environment(\.dismiss) private var dismiss
  @State private var search = ""
  @State private var adding = false
  private var shown: [RepositoryChoice] {
    let query = search.trimmingCharacters(in: .whitespaces)
    return query.isEmpty
      ? choices : choices.filter { $0.title.localizedCaseInsensitiveContains(query) }
  }
  var body: some View {
    NavigationStack {
      Group {
        if choices.count > 8 {
          list.searchable(text: $search, prompt: "Search")
        } else {
          list
        }
      }
      .navigationTitle(title).compactNavigationTitle()
      .toolbar { ToolbarItem(placement: .sheetClose) { SheetCloseButton { dismiss() } } }
    }
    .sheet(isPresented: $adding) { add() }
    .onChange(of: selected) {
      // One just added is picked for the chat.
      dismiss()
    }
    .nativeSheetSize(width: 420, height: 480)
    .presentationDetents(choices.count > 8 ? [.large] : [.medium, .large])
    .presentationDragIndicator(.visible)
  }
  private var list: some View {
    List {
      Section {
        ForEach(shown) { choice in
          Button {
            select(choice.id)
            dismiss()
          } label: {
            HStack(spacing: 12) {
              ProjectAvatar(
                url: RepositorySpelling.avatarURL(choice.repository), cloud: false, size: 24)
              Text(choice.title).foregroundStyle(.primary).lineLimit(1).truncationMode(.middle)
              Spacer(minLength: 8)
              if choice.id == selected {
                Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold))
                  .foregroundStyle(AppTheme.accent)
              }
            }.contentShape(Rectangle())
          }
          .buttonStyle(.plain).accessibilityAddTraits(choice.id == selected ? .isSelected : [])
        }
      }
      Section {
        Button {
          adding = true
        } label: {
          HStack(spacing: 12) {
            Image(systemName: "plus").font(.system(size: 16)).foregroundStyle(.secondary)
              .frame(width: 24)
            Text("Add a \(title.lowercased())").foregroundStyle(.primary)
            Spacer()
          }.contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("repository-add")
      }
    }.settingsList()
  }
}

/// Connects a repository to the account's cloud.
struct ConnectRepositoryView: View {
  /// Connects it and picks it for the chat.
  let connect: (CloudProjectConnectRequest) async throws -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var url = ""
  @State private var branch = "main"
  @State private var isPrivate = true
  @State private var busy = false
  @State private var failure: String?
  private var ready: Bool {
    !busy && ![url, branch].contains { $0.trimmingCharacters(in: .whitespaces).isEmpty }
  }
  var body: some View {
    NavigationStack {
      Form {
        Section {
          TextField("https://github.com/owner/repo", text: $url).verbatimInput()
            .autocorrectionDisabled()
          LabeledContent("Default branch") {
            TextField("main", text: $branch).verbatimInput().autocorrectionDisabled()
              .multilineTextAlignment(.trailing)
          }
          Toggle("Private repository", isOn: $isPrivate).tint(AppTheme.accent)
        } footer: {
          Text(failure ?? "Private repositories need the Zuse GitHub app installed on their owner.")
            .foregroundStyle(failure == nil ? AnyShapeStyle(.secondary) : AnyShapeStyle(.red))
        }
        Section {
          Button {
            Task { await submit() }
          } label: {
            if busy { ProgressView() } else { Text("Connect") }
          }.disabled(!ready)
        }
      }
      .settingsList().navigationTitle("Connect a repository").compactNavigationTitle()
      .toolbar { ToolbarItem(placement: .sheetClose) { SheetCloseButton { dismiss() } } }
    }
    .nativeSheetSize(width: 420, height: 340).presentationDetents([.medium, .large])
  }
  private func submit() async {
    busy = true
    failure = nil
    defer { busy = false }
    do {
      try await connect(
        CloudProjectConnectRequest(repositoryUrl: url, defaultBranch: branch, isPrivate: isPrivate))
      dismiss()
    } catch { failure = error.localizedDescription }
  }
}
