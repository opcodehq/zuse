import Foundation

/// How far back the Usage page looks, today included.
public enum UsagePeriod: Int, CaseIterable, Identifiable, Sendable {
  case week = 7
  case month = 30
  case quarter = 90
  public var id: Int { rawValue }
  public var title: String { "\(rawValue) days" }

  /// Midnight on its first day.
  public func start(now: Date, calendar: Calendar) -> Date {
    let today = calendar.startOfDay(for: now)
    return calendar.date(byAdding: .day, value: 1 - rawValue, to: today) ?? today
  }

  /// What a computer is asked. The phone's time zone decides where a day ends, so every
  /// computer's days line up.
  public func request(now: Date, calendar: Calendar, fresh: Bool) -> [String: JSONValue] {
    [
      "since": .string(start(now: now, calendar: calendar).formatted(.iso8601)),
      "timezone": .string(calendar.timeZone.identifier),
      "forceRefresh": .bool(fresh),
    ]
  }
}

/// Tokens and their estimated cost.
public struct UsageSummary: Equatable, Sendable {
  public enum CostStatus: String, Sendable { case known, partial, unknown }
  public let input: Int
  public let output: Int
  public let cacheRead: Int
  public let cacheWrite: Int
  public let reasoning: Int
  /// Nil when no price is known.
  public let cost: Double?
  public let costStatus: CostStatus
  public var tokens: Int { input + output + cacheRead + cacheWrite + reasoning }

  init(_ value: JSONValue) {
    input = value["inputTokens"].int ?? 0
    output = value["outputTokens"].int ?? 0
    cacheRead = value["cacheReadTokens"].int ?? 0
    cacheWrite = value["cacheCreationTokens"].int ?? 0
    reasoning = value["reasoningTokens"].int ?? 0
    if case .number(let amount) = value["costUsd"] { cost = amount } else { cost = nil }
    costStatus = value["costStatus"].string.flatMap(CostStatus.init) ?? .unknown
  }
}

/// One day, agent, model or project.
public struct UsageGroup: Identifiable, Equatable, Sendable {
  public let id: String
  public let label: String
  public let summary: UsageSummary

  init?(_ value: JSONValue) {
    guard let key = value["key"].string else { return nil }
    id = key
    label = value["label"].string ?? key
    summary = UsageSummary(value)
  }
}

/// A day of the chart; one without usage is a day too.
public struct UsageDay: Identifiable, Equatable, Sendable {
  public let date: Date
  public let summary: UsageSummary?
  public var id: Date { date }
  public var tokens: Int { summary?.tokens ?? 0 }
  public var cost: Double { summary?.cost ?? 0 }
}

/// A computer's usage, or several computers' added up.
public struct UsageReport: Equatable, Sendable {
  public let summary: UsageSummary
  /// The same number of days before; nil when there is nothing to compare with.
  public let previous: UsageSummary?
  public let sessions: Int
  public let agents: [UsageGroup]
  public let models: [UsageGroup]
  public let projects: [UsageGroup]
  private let days: [String: UsageSummary]

  public init?(_ value: JSONValue) {
    guard case .object = value["summary"], case .array(let groups) = value["groups"] else {
      return nil
    }
    summary = UsageSummary(value["summary"])
    if case .object = value["previousSummary"] {
      previous = UsageSummary(value["previousSummary"])
    } else {
      previous = nil
    }
    sessions = value["sessionCount"].int ?? 0
    agents = value["bySource"].array.compactMap(UsageGroup.init)
    models = value["byModel"].array.compactMap(UsageGroup.init)
    projects = value["byProject"].array.compactMap(UsageGroup.init)
    days = Dictionary(
      groups.compactMap(UsageGroup.init).map { ($0.id, $0.summary) },
      uniquingKeysWith: { first, _ in first })
  }

  /// Every day of the period, oldest first. Computers leave out the days without usage.
  public func days(_ period: UsagePeriod, now: Date, calendar: Calendar) -> [UsageDay] {
    let start = period.start(now: now, calendar: calendar)
    return (0..<period.rawValue).compactMap { offset in
      guard let date = calendar.date(byAdding: .day, value: offset, to: start) else { return nil }
      return UsageDay(date: date, summary: days[Self.key(of: date, calendar: calendar)])
    }
  }
  /// How computers name a day: 2026-12-27.
  public static func key(of date: Date, calendar: Calendar) -> String {
    let parts = calendar.dateComponents([.year, .month, .day], from: date)
    return String(format: "%04d-%02d-%02d", parts.year ?? 0, parts.month ?? 0, parts.day ?? 0)
  }

  /// Several computers' answers as one, added up by the rules desktop uses.
  public static func merged(_ answers: [(device: String, report: JSONValue)]) async throws
    -> UsageReport
  {
    // One computer's answer is its own total.
    var value = answers.first?.report ?? .null
    if answers.count > 1 {
      let entries = answers.map {
        JSONValue.object(["device": .string($0.device), "report": $0.report])
      }
      value = try await Task.detached(priority: .userInitiated) {
        try NativePairing().request(["op": .string("usageMerge"), "reports": .array(entries)])
      }.value["report"]
    }
    guard let report = UsageReport(value) else {
      throw ClientError("Usage could not be read. Pull to refresh.")
    }
    return report
  }
}

/// Whether the page counts money or tokens.
public enum UsageMeasure: String, CaseIterable, Identifiable, Sendable {
  case cost, tokens
  public var id: String { rawValue }
  public var title: String { self == .cost ? "Cost" : "Tokens" }

  public func amount(_ summary: UsageSummary) -> Double {
    self == .cost ? summary.cost ?? 0 : Double(summary.tokens)
  }
  public func text(_ summary: UsageSummary) -> String {
    self == .cost ? UsageFormat.money(summary.cost) : UsageFormat.tokens(summary.tokens)
  }
  public func text(_ day: UsageDay) -> String {
    self == .cost
      ? UsageFormat.money(day.summary == nil ? 0 : day.summary?.cost)
      : UsageFormat.tokens(day.tokens)
  }
  /// Largest first; equal ones by name so they keep their places.
  public func ranked(_ groups: [UsageGroup]) -> [UsageGroup] {
    groups.sorted {
      let (a, b) = (amount($0.summary), amount($1.summary))
      return a == b ? $0.label < $1.label : a > b
    }
  }
}

/// Numbers as desktop writes them: 1.2M tokens, $12.40.
public enum UsageFormat {
  public static func tokens(_ count: Int) -> String {
    let units: [(Double, String)] = [(1e3, "K"), (1e6, "M"), (1e9, "B"), (1e12, "T")]
    let value = Double(count)
    guard var unit = units.lastIndex(where: { value >= $0.0 }) else { return String(count) }
    func tenths(_ unit: Int) -> Int { Int((value * 10 / units[unit].0).rounded()) }
    // 999,960 is 1M, not 1000K.
    if tenths(unit) >= 10_000, unit + 1 < units.count { unit += 1 }
    let amount = tenths(unit)
    return "\(amount / 10)" + (amount % 10 == 0 ? "" : ".\(amount % 10)") + units[unit].1
  }
  public static func money(_ amount: Double?) -> String {
    guard let amount, amount.isFinite else { return "No price" }
    return amount.formatted(.currency(code: "USD").locale(Locale(identifier: "en_US")))
  }
  /// "+12% vs previous 7 days"; nil without anything to compare with.
  public static func change(_ now: Double, from before: Double, period: UsagePeriod) -> String? {
    guard before > 0 else { return nil }
    let percent = Int(((now - before) / before * 100).rounded())
    return "\(percent > 0 ? "+" : "")\(percent)% vs previous \(period.title)"
  }
}
