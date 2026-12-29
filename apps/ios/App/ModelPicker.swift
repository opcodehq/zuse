import SwiftUI
import ZuseCore

/// Keeps `NewChatChoices` between launches.
@MainActor @Observable
final class NewChatMemory {
  static let shared = NewChatMemory()
  private static let key = "newChat.choices"
  var choices: NewChatChoices {
    didSet {
      guard choices != oldValue, let data = try? JSONEncoder().encode(choices) else { return }
      UserDefaults.standard.set(data, forKey: Self.key)
    }
  }
  private init() {
    let data = UserDefaults.standard.data(forKey: Self.key)
    var choices = data.flatMap { try? JSONDecoder().decode(NewChatChoices.self, from: $0) }
    // The one choice earlier versions kept.
    if choices == nil, let last = UserDefaults.standard.string(forKey: "cloud.lastProject") {
      choices = NewChatChoices()
      choices?.pick(project: last, repository: nil, place: NewChatChoices.cloudPlace)
    }
    self.choices = choices ?? NewChatChoices()
  }
}

/// A composer's model choice: a button naming it, and the sheet that changes it.
struct ModelPicker {
  let catalog: [ModelProvider]
  let providerID: String
  let modelID: String
  var lockedProvider: String? = nil
  var sample = false
  /// New chats remember the pick for the next one.
  var newChat = false
  var modelOptions: Binding<[String: String]> = .constant([:])
  /// The logins the agents here can run on, and the one picked.
  var logins: [AgentLogin] = []
  var account: String? = nil
  var selectAccount: (AgentLogin) -> Void = { _ in }
  /// Why there is no list, when it couldn't be read.
  var problem: String? = nil
  var refresh: () -> Void = {}
  let select: (String, String) -> Void

  /// The account in use, where there are several.
  private var login: AgentLogin? {
    AgentLogin.current(
      account, of: AgentLogin.choices(in: logins, agent: providerID, model: modelID), in: logins)
  }
  private var model: ModelProvider.Model? {
    catalog.first { $0.id == providerID }?.models.first { $0.id == modelID }
  }
  /// Until the catalog loads, name the model as the transcript does ("Sonnet 4.5").
  private var label: String {
    model?.label
      ?? (providerID.isEmpty
        ? "Model"
        : AgentLabel.label(.object(["harness": .string(providerID), "model": .string(modelID)])))
  }
  /// The level in use, beside the model; nothing for models without levels.
  @MainActor @ViewBuilder func reasoningMenu(presented: Binding<Bool>? = nil) -> some View {
    if let descriptor = model?.reasoning, let levels = descriptor.options, levels.count > 1 {
      ReasoningButton(
        levels: levels,
        selected: modelOptions.wrappedValue[descriptor.id] ?? descriptor.defaultId ?? "",
        shown: presented
      ) { picked in
        modelOptions.wrappedValue[descriptor.id] = picked
        if newChat, !sample {
          NewChatMemory.shared.choices.pick(
            options: modelOptions.wrappedValue, agent: providerID, model: modelID)
        }
      }
      .id(providerID + "/" + modelID).layoutPriority(1)
    }
  }
  @MainActor func button(_ open: @escaping () -> Void) -> some View {
    Button(action: open) {
      HStack(spacing: 5) {
        // Until the chat says which agent it has, there is no logo to show.
        if !providerID.isEmpty { ProviderMark(providerID: providerID, model: label, size: 15) }
        if let login { AccountBadge(login: login) }
        Text(label).lineLimit(1)
      }.font(.system(size: 15, weight: .medium)).foregroundStyle(.secondary)
        .padding(.horizontal, 4).frame(minHeight: 44).contentShape(Rectangle())
    }.buttonStyle(.plain).accessibilityIdentifier("model-picker")
      .accessibilityLabel("Current model: " + label + (login.map { ", account " + $0.name } ?? ""))
  }
  @MainActor var sheet: some View {
    ModelSheet(
      catalog: catalog.filter { lockedProvider == nil || $0.id == lockedProvider },
      agent: providerID, model: modelID, sample: sample, remembers: newChat && !sample,
      options: modelOptions, logins: logins, account: account, selectAccount: selectAccount,
      problem: problem, refresh: refresh, select: select)
  }
}

/// Which of an agent's accounts is in use, in a letter or two beside its logo.
private struct AccountBadge: View {
  let login: AgentLogin
  var body: some View {
    Text(login.initials).font(.system(size: 10, weight: .semibold)).lineLimit(1).fixedSize()
      .padding(.horizontal, 4).frame(minWidth: 16, minHeight: 16)
      .background(Color.secondary.opacity(0.18), in: Capsule())
  }
}

/// A `ModelPicker` that presents its own sheet.
struct ModelPickerButton: View {
  let picker: ModelPicker
  /// Shows the reasoning menu beside the model, where there is room.
  let showsReasoning: Bool
  /// Why the model can't be changed now: the button is dimmed, and a tap says so.
  let blocked: String?
  /// Presents the sheet from a view that outlasts this button.
  var open: (() -> Void)? = nil
  var reasoningShown: Binding<Bool>? = nil
  @State private var presented = false
  @State private var explains = false
  init(
    picker: ModelPicker, showsReasoning: Bool = false, blocked: String? = nil,
    reasoningShown: Binding<Bool>? = nil, open: @escaping () -> Void
  ) {
    self.picker = picker
    self.showsReasoning = showsReasoning
    self.blocked = blocked
    self.reasoningShown = reasoningShown
    self.open = open
  }
  init(
    catalog: [ModelProvider], providerID: String, modelID: String, lockedProvider: String? = nil,
    sample: Bool = false, showsReasoning: Bool = false,
    modelOptions: Binding<[String: String]> = .constant([:]), blocked: String? = nil,
    problem: String? = nil, refresh: @escaping () -> Void = {},
    select: @escaping (String, String) -> Void
  ) {
    self.showsReasoning = showsReasoning
    self.blocked = blocked
    picker = ModelPicker(
      catalog: catalog, providerID: providerID, modelID: modelID, lockedProvider: lockedProvider,
      sample: sample, modelOptions: modelOptions, problem: problem, refresh: refresh,
      select: select)
  }
  var body: some View {
    HStack(spacing: 0) {
      picker.button {
        if blocked != nil {
          explains = true
        } else {
          if let open { open() } else { presented = true }
          picker.refresh()
        }
      }
        .opacity(blocked == nil ? 1 : 0.5).accessibilityHint(blocked ?? "")
        .alert(blocked ?? "", isPresented: $explains) { Button("OK") {} }
        .sheet(isPresented: $presented) { picker.sheet }
        #if DEBUG
          .task {
            if ProcessInfo.processInfo.arguments.contains("--model-sheet-preview") {
              if let open { open() } else { presented = true }
            }
          }
        #endif
      if showsReasoning {
        picker.reasoningMenu(presented: reasoningShown).disabled(blocked != nil)
      }
    }
  }
}

private struct ModelSheet: View {
  let catalog: [ModelProvider]
  let sample: Bool
  let remembers: Bool
  let logins: [AgentLogin]
  let account: String?
  let selectAccount: (AgentLogin) -> Void
  let problem: String?
  let refresh: () -> Void
  let select: (String, String) -> Void
  @Environment(\.dismiss) private var dismiss
  @Binding private var options: [String: String]
  @State private var agent: String
  @State private var model: String
  @State private var search = ""
  init(
    catalog: [ModelProvider], agent: String, model: String, sample: Bool, remembers: Bool,
    options: Binding<[String: String]>, logins: [AgentLogin], account: String?,
    selectAccount: @escaping (AgentLogin) -> Void, problem: String?,
    refresh: @escaping () -> Void, select: @escaping (String, String) -> Void
  ) {
    self.logins = logins
    self.account = account
    self.selectAccount = selectAccount
    self.problem = problem
    self.refresh = refresh
    self.catalog = catalog
    self.sample = sample
    self.remembers = remembers
    self.select = select
    _options = options
    _agent = State(initialValue: agent)
    _model = State(initialValue: model)
  }
  private var memory: NewChatMemory { .shared }
  private var provider: ModelProvider? { catalog.first { $0.id == agent } }
  private var models: [ModelProvider.Model] {
    let all = provider?.models ?? []
    let query = search.trimmingCharacters(in: .whitespaces)
    return query.isEmpty ? all : all.filter { $0.label.localizedCaseInsensitiveContains(query) }
  }
  /// The starred models of every agent here, whichever agent is being looked at.
  private var favorites: [(provider: ModelProvider, model: ModelProvider.Model)] {
    let query = search.trimmingCharacters(in: .whitespaces)
    return memory.choices.favorites(in: catalog).filter {
      query.isEmpty || $0.model.label.localizedCaseInsensitiveContains(query)
    }
  }
  private var reasoning: ModelProvider.Model.OptionDescriptor? {
    provider?.models.first { $0.id == model }?.reasoning
  }
  var body: some View {
    NavigationStack {
      List {
        if catalog.isEmpty {
          Section {
            HStack {
              Text(problem ?? "Loading models…").foregroundStyle(.secondary)
              Spacer(minLength: 8)
              if problem != nil { Button("Retry", action: refresh) }
            }
          }
        }
        // The chat's own agent may no longer be on its computer.
        if catalog.count > 1 || provider == nil {
          Section {
            PillRow(
              pills: catalog.map {
                .init(id: $0.id, title: Self.name($0), provider: $0.id)
              }, selected: agent
            ) { id in
              guard id != agent, let provider = catalog.first(where: { $0.id == id }) else {
                return
              }
              search = ""
              choose(provider, memory.choices.model(in: provider))
            }
            .listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
          }
        }
        let accounts = AgentLogin.choices(in: logins, agent: agent, model: model, picked: account)
        if !accounts.isEmpty {
          let current = AgentLogin.current(account, of: accounts, in: logins)
          Section {
            PillRow(
              pills: accounts.map { .init(id: $0.id, title: $0.name) }, selected: current?.id ?? ""
            ) { id in
              if id != current?.id, let login = accounts.first(where: { $0.id == id }) {
                selectAccount(login)
              }
            }
            // Another agent's accounts start from the beginning of the row.
            .id(accounts.first?.agent)
            .listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            .sensoryFeedback(.selection, trigger: current?.id)
            .accessibilityIdentifier("model-accounts")
          } header: {
            Text("Account")
          } footer: {
            if current == nil { Text("The account picked before isn’t available now.") }
          }
        }
        let favorites = favorites
        if !favorites.isEmpty {
          Section("Favorites") {
            ForEach(favorites, id: \.model.id) { row($0.model, of: $0.provider) }
          }
        }
        Section {
          if let provider {
            ForEach(models.filter { !memory.choices.isFavorite($0.id, agent: provider.id) }) {
              row($0, of: provider)
            }
          }
        } footer: {
          if sample {
            Text("Sample models for preview")
          } else if !remembers {
            Text(
              catalog.count > 1
                ? "Starts with your next message. A different agent gets this chat’s history."
                : "Starts with your next message.")
          }
        }
      }
      .settingsList()
      .modifier(ModelSearch(enabled: (provider?.models.count ?? 0) > 12, text: $search))
      .safeAreaInset(edge: .bottom, spacing: 0) { reasoningBar }
      .animation(.snappy(duration: 0.2), value: model)
      .sensoryFeedback(.selection, trigger: agent + "/" + model)
      .navigationTitle("Model").compactNavigationTitle()
      .toolbar { ToolbarItem(placement: .sheetClose) { SheetCloseButton { dismiss() } } }
    }
    .nativeSheetSize(width: 420, height: 480)
    .presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
  }
  /// A swipe either way stars a model, or takes its star back.
  private func row(_ row: ModelProvider.Model, of provider: ModelProvider) -> some View {
    let selected = row.id == model && provider.id == agent
    let favorite = memory.choices.isFavorite(row.id, agent: provider.id)
    return Button {
      choose(provider, row.id)
    } label: {
      HStack(spacing: 10) {
        ProviderMark(providerID: provider.id, model: row.id, size: 16).foregroundStyle(.secondary)
        Text(row.label).foregroundStyle(.primary)
        Spacer(minLength: 8)
        if selected {
          Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold))
            .foregroundStyle(AppTheme.accent)
        }
      }.contentShape(Rectangle())
    }
    .buttonStyle(.plain).accessibilityIdentifier("model-" + row.id)
    .accessibilityAddTraits(selected ? .isSelected : [])
    .swipeActions(edge: .leading, allowsFullSwipe: true) {
      favoriteButton(row.id, of: provider, favorite)
    }
    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
      favoriteButton(row.id, of: provider, favorite)
    }
  }
  private func favoriteButton(_ id: String, of provider: ModelProvider, _ favorite: Bool)
    -> some View
  {
    Button(
      favorite ? "Remove favorite" : "Favorite", systemImage: favorite ? "star.slash" : "star.fill"
    ) {
      withAnimation(.snappy(duration: 0.25)) {
        memory.choices.toggleFavorite(id, agent: provider.id)
      }
    }
    .labelStyle(.iconOnly).tint(favorite ? .gray : .yellow)
  }
  @ViewBuilder private var reasoningBar: some View {
    if let descriptor = reasoning, let levels = descriptor.options, levels.count > 1 {
      ReasoningSlider(
        levels: levels, selected: options[descriptor.id] ?? descriptor.defaultId ?? ""
      ) { level in
        options[descriptor.id] = level
        if remembers { memory.choices.pick(options: options, agent: agent, model: model) }
      }
      .id(agent + "/" + model).padding(.horizontal, 20)
      .padding(.top, 14).padding(.bottom, 12)
      .background(AppTheme.surface)
      .overlay(alignment: .top) { Divider() }
    }
  }
  private func choose(_ provider: ModelProvider, _ id: String) {
    guard provider.id != agent || id != model else { return }
    agent = provider.id
    model = id
    if sample {
      options = [:]
    } else if remembers {
      options = memory.choices.options(in: provider, model: id)
      memory.choices.pick(agent: provider.id, model: id)
    }
    // An open chat's level follows its model by itself.
    select(provider.id, id)
  }
  private static func name(_ provider: ModelProvider) -> String {
    provider.name.replacingOccurrences(of: " · sample", with: "")
  }
}

private struct ModelSearch: ViewModifier {
  let enabled: Bool
  @Binding var text: String
  func body(content: Content) -> some View {
    if enabled { content.searchable(text: $text, prompt: "Search models") } else { content }
  }
}

/// Names the reasoning level and opens its slider.
private struct ReasoningButton: View {
  let levels: [ModelProvider.Model.OptionDescriptor.Option]
  let selected: String
  /// Kept by the composer, which stays open meanwhile.
  var shown: Binding<Bool>? = nil
  let select: (String) -> Void
  @State private var opened = false
  private var presented: Binding<Bool> { shown ?? $opened }
  var body: some View {
    let label = levels.first { $0.id == selected }?.label ?? "Reasoning"
    Button {
      presented.wrappedValue = true
    } label: {
      // Dimmer than the model it belongs to.
      Text(label).font(.system(size: 15, weight: .medium)).lineLimit(1)
        .foregroundStyle(.tertiary).padding(.horizontal, 4)
        .frame(minHeight: 44).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityLabel("Reasoning: " + label).accessibilityIdentifier("reasoning-picker")
    .popover(isPresented: presented) {
      ReasoningSlider(levels: levels, selected: selected, select: select)
        .padding(18)
        // Nearly the width of a phone; narrower ones clamp it.
        .frame(minWidth: 280, idealWidth: 372, maxWidth: 400)
        .presentationCompactAdaptation(.popover)
    }
  }
}

/// One choice from a few, as capsules in a row that scrolls when they don't fit.
private struct PillRow: View {
  struct Pill: Identifiable {
    let id: String
    let title: String
    var provider: String? = nil
  }
  let pills: [Pill]
  let selected: String
  var inset: CGFloat = 0
  let select: (String) -> Void
  var body: some View {
    ScrollViewReader { proxy in
      ScrollView(.horizontal) {
        HStack(spacing: 8) {
          ForEach(pills) { pill in
            let on = pill.id == selected
            Button {
              select(pill.id)
            } label: {
              HStack(spacing: 6) {
                if let provider = pill.provider { ProviderMark(providerID: provider, size: 15) }
                Text(pill.title).font(.system(size: 15, weight: .medium)).lineLimit(1)
              }
              .foregroundStyle(on ? Color.white : Color.primary)
              .padding(.horizontal, 14).frame(height: 36)
              .background(on ? AppTheme.userBubble : AppTheme.card, in: Capsule())
              .frame(minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain).id(pill.id).accessibilityAddTraits(on ? .isSelected : [])
          }
        }.padding(.horizontal, inset)
      }
      .scrollIndicators(.hidden)
      .onAppear { proxy.scrollTo(selected, anchor: .center) }
    }
  }
}
