import Charts
import SwiftUI
import ZuseCore

/// A computer whose usage counts; `rpc` is nil while it isn't connected.
struct UsageComputer: Identifiable {
  let id: String
  let name: String
  let state: ComputerState
  let rpc: RPCClient?
}

/// Recorded usage. Agents keep their records on the computer they ran on, so every connected
/// computer is asked for its own and the answers are added up as they arrive; one that is off or
/// slow never holds back the others.
@MainActor @Observable final class UsageStore {
  private struct Key: Hashable {
    let period: UsagePeriod
    let computer: String
  }
  private struct Choice: Hashable {
    let period: UsagePeriod
    let picked: String?
  }
  var period = UsagePeriod.week
  var measure = UsageMeasure.cost
  /// The one computer shown; nil for all of them.
  var picked: String?

  private var answers: [Key: JSONValue] = [:]
  private var reports: [Key: UsageReport] = [:]
  private var problems: [Key: String] = [:]
  private var asking: Set<Key> = []
  private var totals: [Choice: (computers: [String], report: UsageReport)] = [:]
  private(set) var totalProblem: String?

  func report(_ computer: UsageComputer) -> UsageReport? {
    reports[Key(period: period, computer: computer.id)]
  }
  func problem(_ computer: UsageComputer) -> String? {
    problems[Key(period: period, computer: computer.id)]
  }
  func loading(_ computer: UsageComputer) -> Bool {
    asking.contains(Key(period: period, computer: computer.id))
  }
  /// Those the totals are for. One that was removed can't stay picked.
  func shown(_ computers: [UsageComputer]) -> [UsageComputer] {
    let one = computers.filter { $0.id == picked }
    return one.isEmpty ? computers : one
  }
  /// The computers in the total: shown ones that have answered.
  func counted(_ computers: [UsageComputer]) -> [UsageComputer] {
    shown(computers).filter { report($0) != nil }
  }
  /// The shown computers added up. While more answers arrive, the last sum of the same choice
  /// stays up.
  func total(_ computers: [UsageComputer]) -> UsageReport? {
    let counted = counted(computers)
    if counted.count == 1 { return report(counted[0]) }
    let ids = Set(shown(computers).map(\.id))
    guard let total = totals[Choice(period: period, picked: picked)],
      ids.isSuperset(of: total.computers)
    else { return nil }
    return total.report
  }

  /// Asks the connected computers. `again` also asks those that answered before, keeping what
  /// they said on screen; `fresh` has them read their records anew.
  func load(_ computers: [UsageComputer], again: Bool, fresh: Bool = false) async {
    await withTaskGroup(of: Void.self) { group in
      for computer in computers {
        guard let rpc = computer.rpc else { continue }
        let key = Key(period: period, computer: computer.id)
        guard !asking.contains(key), again || answers[key] == nil else { continue }
        asking.insert(key)
        group.addTask { await self.ask(rpc, key, fresh: fresh) }
      }
    }
  }
  private func ask(_ rpc: RPCClient, _ key: Key, fresh: Bool) async {
    defer { asking.remove(key) }
    do {
      let answer = try await rpc.call(
        "UsageOverview", key.period.request(now: Date(), calendar: Self.calendar, fresh: fresh))
      try await accept(answer, for: key)
    } catch {
      guard !Task.isCancelled else { return }
      problems[key] =
        ClientError.isMissingMethod(error)
        ? "Update Zuse on it to count its usage" : error.localizedDescription
    }
  }
  private func accept(_ answer: JSONValue, for key: Key) async throws {
    let report = try await UsageReport.merged([(device: key.computer, report: answer)])
    answers[key] = answer
    reports[key] = report
    problems[key] = nil
  }

  /// Adds up what the shown computers have answered; run again whenever `counted` changes.
  func addUp(_ computers: [UsageComputer]) async {
    let choice = Choice(period: period, picked: picked)
    let read = counted(computers).compactMap { computer in
      answers[Key(period: choice.period, computer: computer.id)].map {
        (device: computer.id, report: $0)
      }
    }
    guard read.count > 1 else { return }
    do {
      let report = try await UsageReport.merged(read)
      guard !Task.isCancelled else { return }
      totals[choice] = (read.map(\.device), report)
      totalProblem = nil
    } catch {
      if !Task.isCancelled { totalProblem = error.localizedDescription }
    }
  }

  /// Days as computers name them, in the phone's time zone.
  static var calendar: Calendar {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = .current
    return calendar
  }

  #if DEBUG
    /// Sample answers for `--native-preview`.
    func showSamples() async {
      for period in UsagePeriod.allCases {
        for computer in UsageSamples.computers where computer.state == .connected {
          try? await accept(
            UsageSamples.report(computer.id, period),
            for: Key(period: period, computer: computer.id))
        }
      }
    }
  #endif
}

/// Tokens and estimated cost over every connected computer, or one of them.
struct UsageView: View {
  let workspace: WorkspaceModel
  private var store: UsageStore { workspace.usage }

  /// What asking again depends on: a computer that connects while the page is open is asked then.
  private struct Asked: Equatable {
    let id: String
    let rpc: ObjectIdentifier?
  }
  private func asked(_ computers: [UsageComputer]) -> [Asked] {
    computers.map { computer in
      Asked(id: computer.id, rpc: computer.rpc.map { ObjectIdentifier($0) })
    }
  }
  /// What the sum depends on.
  private struct Counted: Equatable {
    let period: UsagePeriod
    let picked: String?
    let reports: [UsageReport?]
  }

  var body: some View {
    @Bindable var store = store
    let computers = workspace.usageComputers
    let counted = store.counted(computers)
    let total = store.total(computers)
    List {
      if computers.isEmpty {
        InternsEmptyState(
          symbol: "chart.bar", title: "No computers",
          detail: "Usage is recorded on your computers. Add one to see it here."
        )
        .padding(.vertical, 32)
      } else {
        Section {
          VStack(spacing: 10) {
            Picker("Period", selection: $store.period) {
              ForEach(UsagePeriod.allCases) { Text($0.title).tag($0) }
            }
            Picker("Show", selection: $store.measure) {
              ForEach(UsageMeasure.allCases) { Text($0.title).tag($0) }
            }
          }
          .pickerStyle(.segmented).labelsHidden()
          .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
        }
        Section {
          if let total {
            UsageTotal(
              report: total, period: store.period, measure: store.measure,
              coverage: store.shown(computers).count > 1
                ? "\(counted.count) of \(store.shown(computers).count) computers" : nil
            )
            .id(store.period)
          } else {
            waiting(computers, reading: !counted.isEmpty)
          }
        }
        if computers.count > 1 || total == nil { computerRows(computers) }
        if let total, total.summary.tokens > 0 { details(total) }
      }
    }
    .settingsList().navigationTitle("Usage").compactNavigationTitle()
    .refreshable { await store.load(computers, again: true, fresh: true) }
    .task(id: store.period) {
      #if DEBUG
        if UsageSamples.shown { await store.showSamples() }
      #endif
      await store.load(workspace.usageComputers, again: true)
    }
    .onChange(of: asked(computers)) {
      Task { await store.load(workspace.usageComputers, again: false) }
    }
    .task(
      id: Counted(
        period: store.period, picked: store.picked, reports: counted.map { store.report($0) })
    ) { await store.addUp(workspace.usageComputers) }
  }

  @ViewBuilder private func waiting(_ computers: [UsageComputer], reading: Bool) -> some View {
    let shown = store.shown(computers)
    let busy =
      reading && store.totalProblem == nil
      || shown.contains {
        store.loading($0) || ($0.state == .connecting && store.problem($0) == nil)
      }
    HStack(spacing: 10) {
      if busy {
        ProgressView()
        Text("Reading usage…")
      } else {
        Text(
          store.totalProblem
            ?? (shown.contains { store.problem($0) != nil }
              ? "Usage could not be read." : "Connect a computer to see its usage."))
      }
    }
    .foregroundStyle(.secondary).multilineTextAlignment(.center)
    .frame(maxWidth: .infinity, minHeight: 110)
  }

  @ViewBuilder private func computerRows(_ computers: [UsageComputer]) -> some View {
    let several = computers.count > 1
    let all = store.shown(computers).count > 1
    Section("Computers") {
      if several {
        Button {
          store.picked = nil
        } label: {
          UsageComputerRow(
            title: "All computers", icon: "square.stack.3d.up", selected: all)
        }
        .buttonStyle(.plain).accessibilityAddTraits(all ? .isSelected : [])
      }
      ForEach(computers) { computer in
        let report = store.report(computer)
        let chosen = several && !all && store.picked == computer.id
        Button {
          if several { store.picked = computer.id }
        } label: {
          UsageComputerRow(
            title: computer.name, icon: "laptopcomputer", note: note(computer),
            value: report.map { store.measure.text($0.summary) },
            loading: store.loading(computer) && report == nil, selected: chosen)
        }
        .buttonStyle(.plain).accessibilityAddTraits(chosen ? .isSelected : [])
      }
    }
  }
  private func note(_ computer: UsageComputer) -> String? {
    if computer.rpc != nil || computer.state == .connected { return store.problem(computer) }
    if computer.state == .connecting { return "Connecting…" }
    return store.report(computer) == nil ? "Offline, not counted" : "Offline, last known usage"
  }

  @ViewBuilder private func details(_ total: UsageReport) -> some View {
    UsageBreakdown(
      title: "Agents", groups: total.agents, total: total.summary, measure: store.measure,
      marks: true)
    UsageBreakdown(
      title: "Models", groups: total.models, total: total.summary, measure: store.measure)
    UsageBreakdown(
      title: "Projects", groups: total.projects, total: total.summary, measure: store.measure)
    Section {
      LabeledContent("Input", value: UsageFormat.tokens(total.summary.input))
      LabeledContent("Output", value: UsageFormat.tokens(total.summary.output))
      LabeledContent("Cache read", value: UsageFormat.tokens(total.summary.cacheRead))
      LabeledContent("Cache write", value: UsageFormat.tokens(total.summary.cacheWrite))
      if total.summary.reasoning > 0 {
        LabeledContent("Reasoning", value: UsageFormat.tokens(total.summary.reasoning))
      }
    } header: {
      Text("Tokens")
    } footer: {
      Text("Cost is estimated at published model rates. Your actual bill may differ.")
    }
  }
}

/// The headline number, what it covers and the days it is made of.
private struct UsageTotal: View {
  let report: UsageReport
  let period: UsagePeriod
  let measure: UsageMeasure
  let coverage: String?
  @State private var selected: Date?

  var body: some View {
    let calendar = UsageStore.calendar
    let days = report.days(period, now: Date(), calendar: calendar)
    let chosen = selected.flatMap { date in
      days.first { calendar.isDate($0.date, inSameDayAs: date) }
    }
    VStack(alignment: .leading, spacing: 14) {
      VStack(alignment: .leading, spacing: 2) {
        Text(
          chosen.map(Self.name) ?? (measure == .cost ? "Estimated cost" : "Tokens")
        )
        .font(.subheadline).foregroundStyle(.secondary)
        Text(chosen.map(measure.text) ?? measure.text(report.summary))
          .font(.system(.largeTitle, weight: .semibold)).lineLimit(1).minimumScaleFactor(0.6)
        Text(facts).font(.footnote).foregroundStyle(.secondary)
      }
      .accessibilityElement(children: .combine)
      if report.summary.tokens == 0 {
        Text("No usage in the last \(period.title).").foregroundStyle(.secondary)
      } else {
        chart(days, chosen: chosen)
      }
    }
    .padding(.vertical, 6)
  }

  private var facts: String {
    let change = report.previous.flatMap {
      UsageFormat.change(
        measure.amount(report.summary), from: measure.amount($0), period: period)
    }
    let sessions = report.sessions == 1 ? "1 session" : "\(report.sessions) sessions"
    let unpriced =
      measure == .cost && report.summary.costStatus == .partial
      ? "Some models have no price" : nil
    return [change, sessions, coverage, unpriced].compactMap { $0 }.joined(separator: " · ")
  }

  /// One bar a day. Touch one, or slide along, to read it.
  private func chart(_ days: [UsageDay], chosen: UsageDay?) -> some View {
    Chart(days) { day in
      BarMark(
        x: .value("Day", day.date, unit: .day),
        y: .value(measure.title, day.summary.map(measure.amount) ?? 0),
        width: .ratio(0.8)
      )
      .cornerRadius(period == .quarter ? 1 : 4)
      .foregroundStyle(AppTheme.accent)
      .opacity(chosen == nil || chosen?.id == day.id ? 1 : 0.35)
      .accessibilityLabel(Self.name(day))
      .accessibilityValue(measure.text(day))
    }
    .chartXSelection(value: $selected)
    .chartYAxis(.hidden)
    .chartXAxis {
      AxisMarks(values: .automatic(desiredCount: 4)) { _ in
        AxisValueLabel(format: .dateTime.month(.abbreviated).day())
      }
    }
    .frame(height: 150)
  }
  private static func name(_ day: UsageDay) -> String {
    day.date.formatted(.dateTime.month(.abbreviated).day())
  }
}

/// A computer, its part of the total, and whether it is the one shown.
private struct UsageComputerRow: View {
  let title: String
  let icon: String
  var note: String?
  var value: String?
  var loading = false
  let selected: Bool
  var body: some View {
    HStack(spacing: 14) {
      Image(systemName: icon).font(.system(size: 16)).foregroundStyle(.primary.opacity(0.8))
        .frame(width: 22).accessibilityHidden(true)
      VStack(alignment: .leading, spacing: 1) {
        Text(title).lineLimit(1)
        if let note { Text(note).font(.footnote).foregroundStyle(.secondary) }
      }
      Spacer(minLength: 8)
      if loading { ProgressView() }
      if let value { Text(value).monospacedDigit().foregroundStyle(.secondary) }
      if selected {
        Image(systemName: "checkmark").fontWeight(.semibold).accessibilityHidden(true)
      }
    }
    .contentShape(Rectangle())
    .accessibilityElement(children: .combine)
  }
}

/// The biggest of a kind, each with its share of the total.
private struct UsageBreakdown: View {
  let title: String
  let groups: [UsageGroup]
  let total: UsageSummary
  let measure: UsageMeasure
  var marks = false
  @State private var all = false

  var body: some View {
    if !groups.isEmpty {
      let ranked = measure.ranked(groups)
      let whole = measure.amount(total)
      Section(title) {
        ForEach(ranked.prefix(all ? ranked.count : 5)) { group in
          VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
              if marks { ProviderMark(providerID: group.id, size: 18) }
              Text(group.label).lineLimit(1).truncationMode(.middle)
              Spacer(minLength: 8)
              Text(measure.text(group.summary)).monospacedDigit().foregroundStyle(.secondary)
            }
            UsageShare(part: whole > 0 ? measure.amount(group.summary) / whole : 0)
          }
          .padding(.vertical, 4)
          .accessibilityElement(children: .combine)
        }
        if ranked.count > 5 {
          Button(all ? "Show fewer" : "Show all \(ranked.count)") { all.toggle() }
        }
      }
    }
  }
}

private struct UsageShare: View {
  let part: Double
  var body: some View {
    Capsule().fill(.primary.opacity(0.08)).frame(height: 4)
      .overlay(alignment: .leading) {
        GeometryReader { space in
          Capsule().fill(AppTheme.accent)
            .frame(width: space.size.width * min(max(part, 0), 1))
        }
      }
      .accessibilityHidden(true)
  }
}

#if DEBUG
  /// Made-up usage for `--native-preview`, in the shape computers answer with.
  enum UsageSamples {
    static var shown: Bool {
      ProcessInfo.processInfo.arguments.contains("--native-preview")
    }
    static let computers = [
      UsageComputer(id: "sample-laptop", name: "MacBook Pro", state: .connected, rpc: nil),
      UsageComputer(id: "sample-studio", name: "Studio", state: .connected, rpc: nil),
      UsageComputer(id: "sample-office", name: "Office PC", state: .idle, rpc: nil),
    ]

    private static func summary(_ tokens: Double, _ price: Double) -> [String: JSONValue] {
      [
        "inputTokens": .number((tokens * 0.08).rounded()),
        "outputTokens": .number((tokens * 0.03).rounded()),
        "cacheReadTokens": .number((tokens * 0.8).rounded()),
        "cacheCreationTokens": .number((tokens * 0.07).rounded()),
        "reasoningTokens": .number((tokens * 0.02).rounded()),
        "costUsd": .number(tokens / 1e6 * price), "costStatus": .string("known"),
        "recordCount": .number(40), "possibleDuplicateCount": .number(0),
      ]
    }
    private static func group(
      _ key: String, _ label: String, _ tokens: Double, _ price: Double
    ) -> JSONValue {
      .object(
        summary(tokens, price).merging([
          "key": .string(key), "label": .string(label), "startedAt": .null, "endedAt": .null,
          "sourceIds": .array([]),
        ]) { $1 })
    }

    @MainActor static func report(_ computer: String, _ period: UsagePeriod) -> JSONValue {
      let laptop = computer == "sample-laptop"
      let price = laptop ? 0.9 : 1.3
      let calendar = UsageStore.calendar
      let start = period.start(now: Date(), calendar: calendar)
      let loads: [Double] = [9, 14, 6, 21, 17, 0, 4]
      var days: [JSONValue] = []
      var tokens = 0.0
      for offset in 0..<period.rawValue {
        let load = loads[(offset + (laptop ? 0 : 3)) % 7] * 1e6
        guard load > 0, let date = calendar.date(byAdding: .day, value: offset, to: start)
        else { continue }
        let day = UsageReport.key(of: date, calendar: calendar)
        days.append(group(day, day, load, price))
        tokens += load
      }
      let projects =
        laptop
        ? [
          group("/a/website", "website", tokens * 0.6, price),
          group("/a/api", "api", tokens * 0.4, price),
        ]
        : [
          group("/b/website", "website", tokens * 0.3, price),
          group("/b/billing", "billing", tokens * 0.7, price),
        ]
      let sessions = Double(days.count)
      return .object([
        "bucket": .string("daily"), "generatedAt": .string(Date().formatted(.iso8601)),
        "summary": .object(summary(tokens, price)), "sessionCount": .number(sessions * 4),
        "previousSummary": .object(summary(tokens * 0.82, price)),
        "previousSessionCount": .number(sessions * 3), "groups": .array(days),
        "bySource": .array([
          group("claude", "Claude Code", tokens * 0.7, price),
          group("codex", "Codex", tokens * 0.3, price),
        ]),
        "byModel": .array([
          group("claude-opus-5-6", "claude-opus-5-6", tokens * 0.5, price),
          group("claude-sonnet-5-6", "claude-sonnet-5-6", tokens * 0.2, price),
          group("gpt-6-codex", "gpt-6-codex", tokens * 0.3, price),
        ]),
        "byProject": .array(projects), "previousBySource": .array([]),
        "previousByModel": .array([]), "previousByProject": .array([]), "sources": .array([]),
      ])
    }
  }
#endif
