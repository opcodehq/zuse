import SwiftUI
import ZuseCore

/// Pages pushed from the More tab.
enum MoreRoute: Hashable {
  case account, workspace, issues, computers, usage, tailscale, appearance, archived, privacy, help
  case experimental
  #if os(iOS)
    case progress, widgets
  #endif
}

/// The More tab: your account, everything across Interns, your computers and the app's settings.
struct MoreView: View {
  @Bindable var workspace: WorkspaceModel
  /// The wide layout's settings list: its pages open beside it, and Issues and Computers
  /// have their own places in the sidebar.
  var selection: Binding<MoreRoute?>?
  /// iPad floats "Ask anything" over the bottom of the page, ready to start a chat.
  var ask: (() -> Void)?
  @Environment(\.openURL) private var openURL
  @Environment(\.tabletLists) private var tablet
  @AppStorage("native.appearance") private var appearance = "system"
  private var version: String {
    let info = Bundle.main.infoDictionary
    let short = info?["CFBundleShortVersionString"] as? String ?? "1.0"
    let build = info?["CFBundleVersion"] as? String ?? ""
    return build.isEmpty ? short : "\(short) (\(build))"
  }
  private var needsYou: Int {
    workspace.interns.interns.filter { $0.status != .archived }.reduce(0) {
      $0 + $1.issues.filter { $0.details.status == .needsYou }.count
    }
  }
  private var archivedCount: Int {
    workspace.listedArchivedSessions.filter {
      !workspace.internKeepsChat($0.id, threadId: $0.threadId)
    }.count
      + workspace.cloudChats.filter(\.isArchived).count
  }

  var body: some View {
    Group {
      if let selection {
        List(selection: selection) { rows }
      } else {
        List { rows }
      }
    }
    // iPad's full-width sections take taller rows.
    .environment(\.defaultMinListRowHeight, tablet ? 52 : 44)
    .settingsList()
    .safeAreaInset(edge: .bottom) {
      if let ask { TabletAskPill(ask: ask) }
    }
    .navigationTitle(selection == nil ? "More" : "Settings").compactNavigationTitle()
    .disabled(workspace.clearingAccount)
  }

  @ViewBuilder private var rows: some View {
    Section {
      NavigationLink(value: MoreRoute.account) { accountRow }
        .accessibilityIdentifier("more-account")
      if workspace.account.signedIn {
        NavigationLink(value: MoreRoute.workspace) {
          MoreRow(title: "Workspace", icon: "building.2") {
            Text(workspace.selectedWorkspace.title(accountName: workspace.account.displayName))
              .foregroundStyle(.secondary).lineLimit(1)
          }
        }
        .accessibilityIdentifier("more-workspace")
      }
    }
    if selection == nil {
      Section {
        NavigationLink(value: MoreRoute.issues) {
          MoreRow(title: "Issues", icon: "circle.dashed") {
            if needsYou > 0 { InternNeedsYouBadge(count: needsYou) }
          }
        }
        .accessibilityIdentifier("more-issues")
        NavigationLink(value: MoreRoute.computers) {
          MoreRow(title: "Computers", icon: "desktopcomputer") {
            if let state = workspace.computersIndicator {
              HStack(spacing: 6) {
                ComputerStatusDot(state: state, size: 7)
                Text(workspace.connectedComputer ?? state.shortLabel).foregroundStyle(.secondary)
                  .lineLimit(1)
              }
            }
          }
        }
        .accessibilityIdentifier("settings-computers")
      }
    }
    Section("Settings") {
      NavigationLink(value: MoreRoute.usage) {
        MoreRow(title: "Usage", icon: "chart.bar")
      }
      .accessibilityIdentifier("more-usage")
      NavigationLink(value: MoreRoute.tailscale) {
        MoreRow(title: "Tailscale", icon: "point.3.connected.trianglepath.dotted") {
          TailscaleStatusBadge()
        }
      }
      .accessibilityIdentifier("more-tailscale")
      NavigationLink(value: MoreRoute.appearance) {
        MoreRow(title: "Appearance", icon: "circle.lefthalf.filled") {
          Text(appearance.capitalized).foregroundStyle(.secondary)
        }
      }
      #if os(iOS)
        NavigationLink(value: MoreRoute.progress) {
          MoreRow(title: "Live progress", icon: "lock.iphone")
        }
        .accessibilityIdentifier("more-progress")
        NavigationLink(value: MoreRoute.widgets) {
          MoreRow(title: "Widgets", icon: "square.grid.2x2")
        }
        .accessibilityIdentifier("more-widgets")
      #endif
      NavigationLink(value: MoreRoute.archived) {
        MoreRow(title: "Archived chats", icon: "archivebox") {
          if archivedCount > 0 {
            Text("\(archivedCount)").monospacedDigit().foregroundStyle(.secondary)
          }
        }
      }
      NavigationLink(value: MoreRoute.privacy) {
        MoreRow(title: "Privacy", icon: "hand.raised")
      }
      .accessibilityIdentifier("more-privacy")
      NavigationLink(value: MoreRoute.experimental) {
        MoreRow(title: "Experimental", icon: "wand.and.stars")
      }
      .accessibilityIdentifier("more-experimental")
      NavigationLink(value: MoreRoute.help) {
        MoreRow(title: "Help", icon: "questionmark.circle")
      }
      Button {
        openURL(supportAddress)
      } label: {
        MoreRow(title: "Contact support", icon: "envelope")
      }
      .buttonStyle(.plain)
    }
    Section {
      MoreRow(title: "Version", icon: "info.circle") {
        Text(version).foregroundStyle(.secondary).monospacedDigit()
      }
      .accessibilityElement(children: .combine)
    }
  }

  @ViewBuilder private var accountRow: some View {
    let account = workspace.account
    HStack(spacing: 12) {
      AccountAvatar(account: account, size: 34)
      VStack(alignment: .leading, spacing: 1) {
        Text(account.signedIn ? account.displayName ?? account.email ?? "Zuse account" : "Sign in")
          .font(.body.weight(.medium)).lineLimit(1)
        Text(
          account.reauthenticationRequired
            ? "Session expired · sign in again"
            : account.signedIn
              ? (account.displayName != nil ? account.email ?? "Zuse account" : "Zuse account")
              : "Zuse Cloud and linked computers"
        )
        .font(.footnote).foregroundStyle(.secondary).lineLimit(1)
      }
    }
    .padding(.vertical, 2)
    .accessibilityElement(children: .combine)
  }
}

/// A More row: a plain glyph, a title and an optional trailing value.
struct MoreRow<Trailing: View>: View {
  let title: String
  let icon: String
  @ViewBuilder var trailing: Trailing
  var body: some View {
    HStack(spacing: 14) {
      Image(systemName: icon).font(.system(size: 16)).foregroundStyle(.primary.opacity(0.8))
        .frame(width: 22)
        .accessibilityHidden(true)
      Text(title).foregroundStyle(.primary)
      Spacer(minLength: 8)
      trailing
    }
    .contentShape(Rectangle())
  }
}

extension MoreRow where Trailing == EmptyView {
  init(title: String, icon: String) {
    self.init(title: title, icon: icon) { EmptyView() }
  }
}

/// The account's workspaces, to pick the one whose cloud chats the app shows.
struct WorkspaceSettingsView: View {
  @Bindable var workspace: WorkspaceModel
  @State private var loading = false
  /// Shown chosen at once, while the chat being left is put away.
  @State private var choosing: String?
  private var rows: [AccountWorkspace] {
    workspace.accountWorkspaces.isEmpty
      ? [workspace.selectedWorkspace] : workspace.accountWorkspaces
  }
  var body: some View {
    let name = workspace.account.displayName ?? workspace.account.email
    let selected = choosing ?? workspace.selectedWorkspace.id
    List {
      Section {
        ForEach(rows) { row in
          Button {
            choose(row)
          } label: {
            HStack(spacing: 12) {
              VStack(alignment: .leading, spacing: 1) {
                Text(row.title(accountName: name)).foregroundStyle(.primary).lineLimit(1)
                Text(row.subtitle).font(.footnote).foregroundStyle(.secondary)
              }
              Spacer(minLength: 8)
              if row.id == selected {
                Image(systemName: "checkmark").fontWeight(.semibold).accessibilityHidden(true)
              }
            }
            .contentShape(Rectangle())
          }
          .buttonStyle(.plain)
          .disabled(choosing != nil)
          .accessibilityAddTraits(row.id == selected ? .isSelected : [])
          .accessibilityIdentifier("workspace-" + row.id)
        }
        if loading && workspace.accountWorkspaces.isEmpty { ProgressView() }
      } footer: {
        Text(
          workspace.workspacesProblem
            ?? "Cloud chats, repositories and agents belong to a workspace. Your computers stay connected in all of them. Create workspaces and invite people in Zuse on your computer."
        )
      }
    }
    .settingsList().navigationTitle("Workspace").compactNavigationTitle()
    .refreshable { await workspace.refreshWorkspaces() }
    .task {
      loading = true
      await workspace.refreshWorkspaces()
      loading = false
    }
  }
  private func choose(_ row: AccountWorkspace) {
    guard choosing == nil, row.id != workspace.selectedWorkspace.id else { return }
    choosing = row.id
    Task {
      defer { choosing = nil }
      await workspace.selectWorkspace(row)
    }
  }
}

/// The workspace on screen, opening the others: the Chats list's leading button.
struct WorkspaceSwitcher: View {
  let workspace: WorkspaceModel
  var body: some View {
    let name = workspace.account.displayName ?? workspace.account.email
    let title = workspace.selectedWorkspace.title(accountName: name)
    Menu {
      ForEach(workspace.accountWorkspaces) { row in
        Toggle(
          isOn: Binding(
            get: { row.id == workspace.selectedWorkspace.id },
            set: { _ in Task { await workspace.selectWorkspace(row) } })
        ) {
          Text(row.title(accountName: name))
          Text(row.subtitle)
        }
      }
    } label: {
      HStack(spacing: 4) {
        // Cut short here: a toolbar gives a long name all the room the title needs.
        Text(title.count > 14 ? String(title.prefix(13)) + "…" : title)
          .font(.system(size: 15, weight: .medium)).lineLimit(1)
        Image(systemName: "chevron.down").font(.system(size: 10, weight: .bold)).opacity(0.8)
      }
      .contentShape(Rectangle())
    }
    .menuIndicator(.hidden)
    .accessibilityLabel("Workspace: \(title)")
    .accessibilityIdentifier("workspace-switcher")
  }
}

/// Light, dark or following the system.
struct AppearanceSettingsView: View {
  @AppStorage("native.appearance") private var appearance = "system"
  @AppStorage("native.mascotStyle") private var mascotStyle = "flat"
  var body: some View {
    List {
      Picker("Theme", selection: $appearance) {
        Text("System").tag("system")
        Text("Light").tag("light")
        Text("Dark").tag("dark")
      }.pickerStyle(.inline).labelsHidden()
      Section("Intern characters") {
        Picker("Intern characters", selection: $mascotStyle) {
          Text("Flat").tag("flat")
          Text("3D").tag("solid")
        }.pickerStyle(.inline).labelsHidden()
      }
    }
    .settingsList().navigationTitle("Appearance").compactNavigationTitle()
  }
}

/// Every archived chat, on the open computer and in Zuse Cloud, ready to restore.
struct ArchivedChatsView: View {
  @Bindable var workspace: WorkspaceModel
  /// Shows a restored chat in the Chats tab.
  let open: (SessionRow) -> Void
  var body: some View {
    let sessions = workspace.listedArchivedSessions.filter {
      !workspace.internKeepsChat($0.id, threadId: $0.threadId)
    }
    let clouds = workspace.cloudChats.filter(\.isArchived)
    let names = Dictionary(
      workspace.listedProjects.map { ($0.id, $0.name) }, uniquingKeysWith: { first, _ in first })
    List {
      ForEach(sessions) { session in
        ArchivedChatRow(
          title: session.title.isEmpty ? "New chat" : session.title, cloud: false,
          project: names[session.projectId], busy: workspace.restoringChats.contains(session.id)
        ) { reopen in
          Task {
            guard await workspace.restoreChat(session), reopen else { return }
            open(workspace.listedSessions.first { $0.id == session.id } ?? session)
          }
        }
        .chatsRow()
      }
      ForEach(clouds) { chat in
        ArchivedChatRow(
          title: chat.title.isEmpty ? "Untitled chat" : chat.title, cloud: true,
          project: chat.repositoryName,
          busy: workspace.cloudRequestsBusy.contains(chat.workspaceId)
        ) { reopen in
          Task {
            guard await workspace.controlCloud(chat, action: .unarchive), reopen,
              let fresh = workspace.cloudChats.first(where: { $0.id == chat.id }), !fresh.isArchived
            else { return }
            workspace.openCloud(fresh)
          }
        }
        .chatsRow()
      }
      if sessions.isEmpty && clouds.isEmpty {
        InternsEmptyState(
          symbol: "archivebox", title: "No archived chats",
          detail: "Swipe a chat to archive it. It waits here, ready to restore."
        )
        .chatsRow(minHeight: 0).padding(.top, 64)
      }
    }
    .listStyle(.plain)
    .scrollContentBackground(.hidden).background(AppTheme.surface)
    .navigationTitle("Archived chats").compactNavigationTitle()
  }
}
