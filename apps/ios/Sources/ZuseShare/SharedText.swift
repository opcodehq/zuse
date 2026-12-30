import Foundation

/// How shared text becomes part of a message.
public enum SharedText {
  /// What another app sent as a title and a text. A page's title goes on the line above its link.
  public static func compose(title: String?, text: String?) -> String {
    let title = trimmed(title)
    let body = trimmed(text)
    if body.isEmpty { return title }
    if title.isEmpty || body.contains(title) { return body }
    return title + (isLink(body) ? "\n" : "\n\n") + body
  }
  /// `draft` with `shared` after what is already written.
  public static func append(_ shared: String, to draft: String) -> String {
    if trimmed(shared).isEmpty { return draft }
    if trimmed(draft).isEmpty { return shared }
    let kept = draft.reversed().drop(while: \.isWhitespace).reversed()
    return String(kept) + "\n\n" + shared
  }

  private static func trimmed(_ text: String?) -> String {
    (text ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
  }
  private static func isLink(_ text: String) -> Bool {
    (text.hasPrefix("https://") || text.hasPrefix("http://"))
      && !text.contains(where: \.isWhitespace)
  }
}
