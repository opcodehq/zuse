import Foundation
import Testing

@testable import ZuseCore

struct UsageTests {
  private let now = try! Date("2026-12-27T03:00:00Z", strategy: .iso8601)
  private var newYork: Calendar {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(identifier: "America/New_York")!
    return calendar
  }
  private func json(_ text: String) throws -> JSONValue { try JSONValue(json: Data(text.utf8)) }
  private func report() throws -> JSONValue {
    try json(
      """
      {"summary":{"inputTokens":10,"outputTokens":5,"costUsd":null,"costStatus":"unknown"},
      "previousSummary":null,"sessionCount":2,"bySource":[],"byProject":[],
      "groups":[{"key":"2026-12-25","label":"2026-12-25","inputTokens":15,"costUsd":1.5}],
      "byModel":[{"key":"b","label":"b","inputTokens":9},{"key":"a","label":"a","inputTokens":9},
      {"key":"c","label":"c","inputTokens":1,"costUsd":2}]}
      """)
  }

  @Test func daysFollowThePhonesTimeZoneAndIncludeQuietOnes() throws {
    // Still the 26th in New York.
    let request = UsagePeriod.week.request(now: now, calendar: newYork, fresh: false)
    #expect(request["since"] == .string("2026-12-20T05:00:00Z"))
    let days = try #require(UsageReport(try report())).days(.week, now: now, calendar: newYork)
    #expect(days.count == 7)
    #expect(days.map(\.tokens) == [0, 0, 0, 0, 0, 15, 0])
    #expect(UsageMeasure.cost.text(days[5]) == "$1.50")
    #expect(UsageMeasure.cost.text(days[6]) == "$0.00")
  }

  @Test func ranksByWhatIsShown() throws {
    let models = try #require(UsageReport(try report())).models
    #expect(UsageMeasure.tokens.ranked(models).map(\.id) == ["a", "b", "c"])
    #expect(UsageMeasure.cost.ranked(models).map(\.id) == ["c", "a", "b"])
  }

  @Test func writesNumbersLikeDesktop() {
    #expect(UsageFormat.tokens(999) == "999")
    #expect(UsageFormat.tokens(1_234) == "1.2K")
    #expect(UsageFormat.tokens(999_960) == "1M")
    #expect(UsageFormat.money(1234.5) == "$1,234.50")
    #expect(UsageFormat.money(nil) == "No price")
    #expect(UsageFormat.change(3, from: 2, period: .week) == "+50% vs previous 7 days")
    #expect(UsageFormat.change(3, from: 0, period: .week) == nil)
  }

  @Test func refusesAnythingButAReport() async throws {
    let alone = try await UsageReport.merged([(device: "laptop", report: try report())])
    #expect(alone.summary.tokens == 15)
    await #expect(throws: ClientError.self) {
      try await UsageReport.merged([(device: "laptop", report: .null)])
    }
  }
}
