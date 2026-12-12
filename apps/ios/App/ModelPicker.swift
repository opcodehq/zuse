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
  /// New chats remember the pick for the next one and name the reasoning on the button.
  var newChat = false
  var modelOptions: Binding<[String: String]> = .constant([:])
  let select: (String, String) -> Void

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
  private var reasoning: String? {
    guard newChat, let descriptor = model?.reasoning else { return nil }
    let level = modelOptions.wrappedValue[descriptor.id] ?? descriptor.defaultId
    return descriptor.options?.first { $0.id == level }?.label
  }
  @MainActor func button(_ open: @escaping () -> Void) -> some View {
    Button(action: open) {
      HStack(spacing: 5) {
        // Until the chat says which agent it has, there is no logo to show.
        if !providerID.isEmpty { ProviderMark(providerID: providerID, size: 15) }
        Text(label).lineLimit(1)
        if let reasoning {
          Text(reasoning).foregroundStyle(.tertiary).lineLimit(1).layoutPriority(1)
        }
      }.font(.system(size: 15, weight: .medium)).foregroundStyle(.secondary)
        .padding(.horizontal, 6).frame(minHeight: 44).contentShape(Rectangle())
    }.buttonStyle(.plain).accessibilityIdentifier("model-picker")
      .accessibilityLabel(
        "Current model: " + [label, reasoning].compactMap { $0 }.joined(separator: ", "))
  }
  @MainActor var sheet: some View {
    ModelSheet(
      catalog: catalog.filter { lockedProvider == nil || $0.id == lockedProvider },
      agent: providerID, model: modelID, sample: sample, remembers: newChat && !sample,
      options: modelOptions, select: select)
  }
}

/// A `ModelPicker` that presents its own sheet.
struct ModelPickerButton: View {
  let picker: ModelPicker
  @State private var presented = false
  init(
    catalog: [ModelProvider], providerID: String, modelID: String, lockedProvider: String? = nil,
    sample: Bool = false, modelOptions: Binding<[String: String]> = .constant([:]),
    select: @escaping (String, String) -> Void
  ) {
    picker = ModelPicker(
      catalog: catalog, providerID: providerID, modelID: modelID, lockedProvider: lockedProvider,
      sample: sample, modelOptions: modelOptions, select: select)
  }
  var body: some View {
    picker.button { presented = true }
      .sheet(isPresented: $presented) { picker.sheet }
      #if DEBUG
        .task {
          if ProcessInfo.processInfo.arguments.contains("--model-sheet-preview") {
            presented = true
          }
        }
      #endif
  }
}

private struct ModelSheet: View {
  let catalog: [ModelProvider]
  let sample: Bool
  let remembers: Bool
  let select: (String, String) -> Void
  @Environment(\.dismiss) private var dismiss
  @Binding private var options: [String: String]
  @State private var agent: String
  @State private var model: String
  @State private var search = ""
  init(
    catalog: [ModelProvider], agent: String, model: String, sample: Bool, remembers: Bool,
    options: Binding<[String: String]>, select: @escaping (String, String) -> Void
  ) {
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
  private var reasoning: ModelProvider.Model.OptionDescriptor? {
    provider?.models.first { $0.id == model }?.reasoning
  }
  var body: some View {
    NavigationStack {
      List {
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
        Section {
          ForEach(models) { row in
            Button {
              if let provider { choose(provider, row.id) }
            } label: {
              HStack(spacing: 10) {
                ProviderMark(providerID: agent, size: 16).foregroundStyle(.secondary)
                Text(row.label).foregroundStyle(.primary)
                Spacer(minLength: 8)
                if row.id == model {
                  Image(systemName: "checkmark").font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(AppTheme.accent)
                }
              }.contentShape(Rectangle())
            }
            .buttonStyle(.plain).accessibilityIdentifier("model-" + row.id)
            .accessibilityAddTraits(row.id == model ? .isSelected : [])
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
  @ViewBuilder private var reasoningBar: some View {
    if let descriptor = reasoning, let levels = descriptor.options, levels.count > 1 {
      VStack(alignment: .leading, spacing: 8) {
        Text("Reasoning").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
          .padding(.horizontal, 20)
        PillRow(
          pills: levels.map { .init(id: $0.id, title: $0.label) },
          selected: options[descriptor.id] ?? descriptor.defaultId ?? "", inset: 16
        ) { level in
          options[descriptor.id] = level
          if remembers { memory.choices.pick(options: options, agent: agent, model: model) }
        }
      }
      .padding(.top, 12).padding(.bottom, 8)
      .background(AppTheme.surface)
      .overlay(alignment: .top) { Divider() }
    }
  }
  private func choose(_ provider: ModelProvider, _ id: String) {
    guard provider.id != agent || id != model else { return }
    agent = provider.id
    model = id
    options = sample ? [:] : memory.choices.options(in: provider, model: id)
    if remembers { memory.choices.pick(agent: provider.id, model: id) }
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
