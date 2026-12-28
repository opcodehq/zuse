import UIKit
import UniformTypeIdentifiers
import ZuseShare

/// What another app put on the share sheet: text and links as one text, the rest as files.
@MainActor struct SharedContent {
  /// A file another app offers, copied when asked for.
  struct Offer {
    let file: SharedFile
    fileprivate let provider: NSItemProvider
    fileprivate let type: UTType
  }
  let text: String
  let files: [Offer]
  var isEmpty: Bool { text.isEmpty && files.isEmpty }

  init(_ items: [NSExtensionItem]) async {
    var texts: [String] = []
    var files: [Offer] = []
    for item in items {
      var written: [String] = []
      for provider in item.attachments ?? [] {
        switch Self.kind(of: provider) {
        case .text(let type):
          if let text = await provider.text(type) { written.append(text) }
        case .file(let type):
          let name = Self.name(provider.suggestedName, type: type, number: files.count + 1)
          files.append(
            Offer(
              file: SharedFile(name: name, type: type.identifier), provider: provider, type: type))
        case nil: break
        }
      }
      let title = item.attributedTitle?.string ?? item.attributedContentText?.string
      texts.append(SharedText.compose(title: title, text: written.joined(separator: "\n")))
    }
    text = texts.filter { !$0.isEmpty }.joined(separator: "\n\n")
    self.files = files
  }

  private enum Kind {
    case text(UTType)
    case file(UTType)
  }
  /// A picture may also offer its link, and a text file its text: what it is comes first.
  private static func kind(of provider: NSItemProvider) -> Kind? {
    let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
    let media = types.first { $0.conforms(to: .image) || $0.conforms(to: .audiovisualContent) }
    if let media { return .file(media) }
    let data = types.first { $0.conforms(to: .data) && !$0.conforms(to: .url) }
    if types.contains(.fileURL) { return .file(data ?? .fileURL) }
    if let link = types.first(where: { $0.conforms(to: .url) }) { return .text(link) }
    if let plain = types.first(where: { $0.conforms(to: .plainText) }) { return .text(plain) }
    return data.map { .file($0) }
  }
  /// Photos and scans come without an extension, which agents read a file's type from.
  private static func name(_ suggested: String?, type: UTType, number: Int) -> String {
    let base = suggested ?? (type.conforms(to: .image) ? "Photo \(number)" : "File \(number)")
    let written = UTType(filenameExtension: (base as NSString).pathExtension)
    guard written == nil || written?.isDynamic == true,
      let ending = type.preferredFilenameExtension
    else { return base }
    return base + "." + ending
  }
}

extension SharedContent.Offer {
  /// Hands `keep` a copy of the file that lasts until it returns.
  @MainActor func copy(_ keep: @escaping @Sendable (URL) throws -> Void) async throws {
    if type != .fileURL {
      do { return try await provider.copy(type, keep) } catch {
        // A picture or bytes an app holds only in memory have no file to copy.
      }
    }
    let url: URL
    switch await provider.item(type) {
    case .url(let file): return try keep(file)
    case .data(let data):
      url = URL.temporaryDirectory.appending(path: UUID().uuidString)
      try data.write(to: url)
    case .text, nil: throw CocoaError(.fileReadUnknown)
    }
    defer { try? FileManager.default.removeItem(at: url) }
    try keep(url)
  }
}

private enum LoadedItem: Sendable {
  case url(URL)
  case text(String)
  case data(Data)
}

extension NSItemProvider {
  @MainActor fileprivate func text(_ type: UTType) async -> String? {
    switch await item(type) {
    case .text(let text): return text
    case .url(let url):
      return url.isFileURL ? try? String(contentsOf: url, encoding: .utf8) : url.absoluteString
    case .data(let data): return String(data: data, encoding: .utf8)
    case nil: return nil
    }
  }
  @MainActor fileprivate func item(_ type: UTType) async -> LoadedItem? {
    await withCheckedContinuation { continuation in
      loadItem(forTypeIdentifier: type.identifier, options: nil) { item, _ in
        let loaded: LoadedItem? =
          if let url = item as? URL {
            .url(url)
          } else if let text = item as? String {
            .text(text)
          } else if let data = item as? Data {
            .data(data)
          } else if let image = item as? UIImage {
            image.pngData().map { .data($0) }
          } else {
            nil
          }
        continuation.resume(returning: loaded)
      }
    }
  }
  /// The file lasts only as long as the callback, so it is kept there.
  @MainActor fileprivate func copy(
    _ type: UTType, _ keep: @escaping @Sendable (URL) throws -> Void
  ) async throws {
    try await withCheckedThrowingContinuation {
      (continuation: CheckedContinuation<Void, any Error>) in
      _ = loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
        continuation.resume(
          with: Result {
            guard let url else { throw error ?? CocoaError(.fileReadUnknown) }
            try keep(url)
          })
      }
    }
  }
}
