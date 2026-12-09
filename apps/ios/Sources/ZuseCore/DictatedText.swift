import Foundation

/// What has been said so far, pieced together from what a speech recognizer reports: guesses at
/// the sentence being spoken, each replacing the last, until it settles and the next begins.
public struct DictatedText: Equatable, Sendable {
  private var settled = ""
  private var guess = ""
  private var last = ""
  public init() {}

  public var text: String { Self.join(settled, guess) }

  /// `closing` marks a recognizer's last word, which can repeat the sentence it just settled, or
  /// everything.
  public mutating func hear(_ heard: String, settled done: Bool, closing: Bool = false) {
    let heard = heard.trimmingCharacters(in: .whitespacesAndNewlines)
    if closing, guess.isEmpty, heard == last || heard.isEmpty { return }
    if closing, !settled.isEmpty, heard.hasPrefix(settled) {
      settled = ""
    } else if startsOver(heard) {
      settle(guess)
    }
    guess = heard
    if done || closing { settle(heard) }
  }

  /// Adds it to something already written.
  public func appended(to text: String) -> String { Self.join(text, self.text) }

  private mutating func settle(_ sentence: String) {
    settled = Self.join(settled, sentence)
    last = sentence
    guess = ""
  }
  /// Some recognizers go on to the next sentence without saying the last one had settled.
  private func startsOver(_ heard: String) -> Bool {
    func firstWord(_ text: String) -> Substring? {
      text.split(whereSeparator: { !$0.isLetter && !$0.isNumber }).first
    }
    return !heard.isEmpty && heard.count * 2 < guess.count
      && firstWord(heard)?.lowercased() != firstWord(guess)?.lowercased()
  }
  private static func join(_ first: String, _ second: String) -> String {
    if first.isEmpty || second.isEmpty { return first + second }
    return first.last?.isWhitespace == true ? first + second : first + " " + second
  }
}
