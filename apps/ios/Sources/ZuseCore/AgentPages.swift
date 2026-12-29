import Foundation

/// A web page an agent made, set in a document that keeps it to itself.
public enum AgentPages {
  /// What desktop draws at most.
  public static let limit = 256_000
  private static let policy =
    "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; "
    + "connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'"

  /// `source` after the policy, the theme and `styles`, which come first so it can't lift them.
  public static func document(_ source: String, dark: Bool, styles: String, charts: String)
    -> String
  {
    let scheme = dark ? "dark" : "light"
    let colors =
      dark
      ? "--bg: #0f0f0f; --text: #ededeb; --muted: #aaaaa4; --accent: #89ca21; --panel: #1f1f1f; --border: #323232;"
      : "--bg: #f7f7f5; --text: #171716; --muted: #686862; --accent: #486900; --panel: #ffffff; --border: #dcdcd8;"
    let body = source.replacingOccurrences(
      of: "<!doctype[^>]*>", with: "", options: [.regularExpression, .caseInsensitive])
    return "<!doctype html><html data-theme=\"\(scheme)\"><head>"
      + "<meta http-equiv=\"Content-Security-Policy\" content=\"\(policy)\"><meta charset=\"utf-8\">"
      + "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">"
      + "<style>:root { color-scheme: \(scheme); \(colors) }\n\(styles)</style>"
      + "<script>\(charts)\n\(report)</script></head><body>\(body)</body></html>"
  }

  /// The height in a page's title, in points. A page that names itself says nothing.
  public static func height(title: String?) -> Double? {
    guard let title, title.hasPrefix(prefix), let height = Int(title.dropFirst(prefix.count)),
      (1...100_000).contains(height)
    else { return nil }
    return Double(height)
  }

  private static let prefix = "zuse-height:"
  private static let report =
    "(() => { let last = 0; const report = () => { const height = Math.ceil(document.body.getBoundingClientRect().height);"
    + " if (height === last) return; last = height; document.title = '\(prefix)' + height; };"
    + " addEventListener('DOMContentLoaded', () => { new ResizeObserver(report).observe(document.body); report(); }); })();"
}
