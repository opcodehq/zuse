import SwiftUI
import ZuseAgentWidgets
import ZuseCore
import ZuseWidgetLook

/// A widget an agent made, in the chat it was made in. Links open in the browser; a button without
/// one opens this chat on the Home Screen, so here it does nothing.
struct AgentWidgetCard: View {
  let json: Data
  #if os(iOS)
    @Environment(HomeWidgets.self) private var widgets: HomeWidgets?
  #endif
  private var widget: AgentWidget? { try? JSONDecoder().decode(AgentWidget.self, from: json) }

  var body: some View {
    if let widget {
      Group {
        #if os(iOS)
          if let widgets {
            AgentWidgetTile(widget: widget) {
              AddToHomeScreen(title: widget.title) { widgets.choose(json) }
            }
            // One that is on the Home Screen already takes over what is new in it.
            .task(id: json) { widgets.saw(json) }
          } else {
            AgentWidgetTile(widget: widget) { EmptyView() }
          }
        #else
          AgentWidgetTile(widget: widget) {
            Label("Add it to your Home Screen in Zuse on your phone.", systemImage: "iphone")
              .font(.caption).foregroundStyle(.secondary).padding(.vertical, 12)
          }
        #endif
      }
      .frame(maxWidth: 360, alignment: .leading)
      .padding(.vertical, 6)
    } else {
      Text("Update Zuse to see this widget.").foregroundStyle(.secondary)
    }
  }
}

/// A widget as it looks on the Home Screen, at its full height, over what a person can do with the
/// widget itself.
struct AgentWidgetTile<Actions: View>: View {
  let widget: AgentWidget
  var saved: Text?
  @ViewBuilder let actions: Actions
  var body: some View {
    VStack(alignment: .leading, spacing: 0) {
      AgentWidgetView(widget, saved: saved, size: .card) { $0 }
        .fixedSize(horizontal: false, vertical: true)
        .padding(9).padding(.bottom, endsInLine ? -2 : 0)
        .background(Look.card, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
        .overlay {
          RoundedRectangle(cornerRadius: 24, style: .continuous)
            .strokeBorder(Look.text.opacity(0.1))
        }
      if Actions.self != EmptyView.self {
        HStack(spacing: 0) { actions }.padding(.horizontal, 6)
      }
    }
    .accessibilityElement(children: .contain)
    .accessibilityIdentifier("agent-widget")
  }
  /// The last line of a list has its own room below it.
  private var endsInLine: Bool {
    if case .list = widget.items.last { true } else { false }
  }
}

#if os(iOS)
  import WidgetKit

  /// The widgets this phone can put on the Home Screen: those of the computers it connects to, and
  /// those a person added from a cloud chat. They change while Zuse is open here.
  @MainActor @Observable final class HomeWidgets {
    private(set) var all: [AgentWidget] = []
    /// Why the last removal didn't happen.
    var problem: String?

    @ObservationIgnored private unowned let workspace: WorkspaceModel
    @ObservationIgnored private let store = AgentWidgetStore.shared

    init(_ workspace: WorkspaceModel) {
      self.workspace = workspace
      #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("--widget-preview") {
          _ = try? store?.replace("preview", with: AgentWidget.previews)
          WidgetCenter.shared.reloadTimelines(ofKind: "agent")
        }
      #endif
      all = store?.all() ?? []
    }

    func connected(_ place: ComputerConnection) {
      guard !place.source.isCloud else { return }
      Task { await fetch(from: place) }
    }
    func refresh() { workspace.connectedPlaces.forEach(connected) }
    /// A computer from before this doesn't know the method.
    private func fetch(from place: ComputerConnection) async {
      guard let answer = try? await place.rpc?.call("ListPhoneWidgets", [:]) else { return }
      let widgets = answer["widgets"].array.compactMap { try? JSONEncoder().encode($0) }
      changed { try $0.replace(place.source.key, with: widgets) }
    }

    /// The person wants this one next on the Home Screen.
    func choose(_ json: Data) {
      let computer = workspace.focused.flatMap { $0.source.isCloud ? nil : $0.source.key }
      changed { try $0.choose(json, from: computer ?? AgentWidgetStore.cloud) }
    }
    func choose(_ widget: AgentWidget) { changed { try $0.choose(widget.id) } }
    func saw(_ json: Data) { changed { try $0.update(json) } }
    func forget(_ computer: String) { changed { try $0.forget { $0 == computer } } }
    /// Computers paired with this phone itself stay, and so do their widgets.
    func signOut() {
      changed { try $0.forget { $0 == AgentWidgetStore.cloud || $0.hasPrefix("environment:") } }
    }

    /// Deletes a widget on its computer too, so it has to be connected.
    func delete(_ widget: AgentWidget) async {
      if let source = store?.source(of: widget.id), workspace.isListed(source) {
        guard let rpc = workspace.connectedPlaces.first(where: { $0.source.key == source })?.rpc
        else {
          problem = "The computer that made this widget isn’t connected."
          return
        }
        do { _ = try await rpc.call("DeletePhoneWidget", ["id": .string(widget.id)]) } catch {
          problem = error.localizedDescription
          return
        }
      }
      changed { try $0.remove(widget.id) }
    }

    func link(in url: URL) -> URL? { store.flatMap { AgentWidgetLink.target(of: url, in: $0) } }

    private func changed(_ change: (AgentWidgetStore) throws -> Bool) {
      guard let store, (try? change(store)) == true else { return }
      all = store.all()
      WidgetCenter.shared.reloadTimelines(ofKind: "agent")
    }
  }

  private struct AddToHomeScreen: View {
    let title: String
    let choose: () -> Void
    @State private var adding = false
    var body: some View {
      Button {
        choose()
        adding = true
      } label: {
        Label("Add to Home Screen", systemImage: "plus.circle").font(.subheadline.weight(.medium))
          .frame(maxWidth: .infinity, minHeight: 46, alignment: .leading)
          .contentShape(Rectangle())
      }
      .buttonStyle(.borderless).tint(.primary)
      .accessibilityIdentifier("add-widget")
      .sheet(isPresented: $adding) { AddWidgetSteps(title: title) }
    }
  }

  /// iOS doesn't let apps place widgets, so this says how.
  private struct AddWidgetSteps: View {
    let title: String
    @Environment(\.dismiss) private var dismiss
    private var steps: [LocalizedStringKey] {
      [
        "Go to your Home Screen, and touch and hold an empty spot.",
        "Tap **Edit**, then **Add Widget**, and search for **Zuse**.",
        "Swipe to **Made by your agents** and add it. It starts with “\(title)”.",
        "For another one, touch and hold the widget and tap **Edit Widget**.",
      ]
    }
    var body: some View {
      NavigationStack {
        ScrollView {
          VStack(alignment: .leading, spacing: 18) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, step in
              HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text("\(index + 1)").font(.subheadline.weight(.semibold)).monospacedDigit()
                  .foregroundStyle(.secondary).frame(width: 16)
                Text(step)
              }
              .accessibilityElement(children: .combine)
            }
          }
          .frame(maxWidth: .infinity, alignment: .leading)
          .padding(20)
        }
        .navigationTitle("Add to Home Screen").compactNavigationTitle()
        .toolbar {
          ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
        }
      }
      .presentationDetents([.medium, .large])
      .presentationBackground(AppTheme.surface)
    }
  }

  /// Settings: every widget this phone knows.
  struct HomeWidgetsView: View {
    @Bindable var widgets: HomeWidgets
    @State private var deleting: AgentWidget?

    var body: some View {
      List {
        ForEach(widgets.all) { widget in
          Section {
            AgentWidgetTile(
              widget: widget, saved: Text(widget.updated, format: .relative(presentation: .named))
            ) {
              AddToHomeScreen(title: widget.title) { widgets.choose(widget) }
              Button("Delete \(widget.title)", systemImage: "trash") { deleting = widget }
                .labelStyle(.iconOnly).buttonStyle(.borderless).tint(.secondary)
                .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
            }
            .listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
          }
        }
      }
      .settingsList()
      .overlay {
        if widgets.all.isEmpty {
          ContentUnavailableView(
            "No widgets yet", systemImage: "square.grid.2x2",
            description: Text(
              "Ask an agent for one, such as “a widget with my open pull requests”. It shows in the chat, and here."
            ))
        }
      }
      .navigationTitle("Widgets").compactNavigationTitle()
      .confirmationDialog(
        "Delete “\(deleting?.title ?? "")”?",
        isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
        titleVisibility: .visible, presenting: deleting
      ) { widget in
        Button("Delete", role: .destructive) { Task { await widgets.delete(widget) } }
      } message: { _ in
        Text("It also goes from your Home Screen and the computer that made it.")
      }
      .alert(
        "The widget wasn’t deleted",
        isPresented: Binding(
          get: { widgets.problem != nil }, set: { if !$0 { widgets.problem = nil } })
      ) {
        Button("OK") {}
      } message: {
        Text(widgets.problem ?? "")
      }
      .task { widgets.refresh() }
    }
  }
#endif

#if DEBUG
  extension AgentWidget {
    /// What `--widget-preview` shows in its chat and in the settings.
    static let previews: [Data] = {
      let now = Int64(Date.now.timeIntervalSince1970 * 1000)
      let json = #"[{"id":"widget-1","title":"Open pull requests","chatId":"preview-session","updatedAt":\#(now - 4 * 60_000),"items":[{"type":"row","items":[{"type":"number","value":"4","label":"Open"},{"type":"number","value":"1","label":"Failed","tone":"bad"},{"type":"number","value":"2","label":"To review"}]},{"type":"list","items":[{"text":"Fix the login page","detail":"Checks failed","tone":"bad","link":"https://example.com/pulls/41"},{"text":"Add dark mode to the charts","detail":"Approved","tone":"good","link":"https://example.com/pulls/38"},{"text":"Update the setup guide","detail":"In review","link":"https://example.com/pulls/35"}]},{"type":"button","label":"Open all","link":"https://example.com/pulls"}]},{"id":"widget-2","title":"Release 2.4","chatId":"preview-session","updatedAt":\#(now - 50 * 60_000),"items":[{"type":"text","text":"Ships on Friday","style":"title"},{"type":"gauge","label":"Tests","value":0.92,"text":"184 of 200","tone":"good"},{"type":"gauge","label":"Translations","value":0.6},{"type":"list","items":[{"text":"Write the release notes","done":true},{"text":"Ask design for the pictures","done":false}]},{"type":"button","label":"Ask about it"}]}]"#
      let widgets = try? JSONDecoder().decode([JSONValue].self, from: Data(json.utf8))
      return (widgets ?? []).compactMap { try? JSONEncoder().encode($0) }
    }()
  }
#endif
