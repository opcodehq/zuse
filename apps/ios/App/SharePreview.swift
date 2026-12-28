#if DEBUG && os(iOS)
  import UIKit
  import ZuseShare

  /// `--share-preview` starts with something shared to the app, in a folder of its own.
  /// `--share-preview=cut-short` has a file that didn't arrive.
  enum SharePreview {
    static var inbox: ShareInbox? {
      let arguments = ProcessInfo.processInfo.arguments
      guard let choice = arguments.first(where: { $0.hasPrefix("--share-preview") }) else {
        return nil
      }
      let folder = URL.temporaryDirectory.appending(path: "SharePreview")
      try? FileManager.default.removeItem(at: folder)
      let inbox = ShareInbox(directory: folder.appending(path: "Shares"))
      do {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        try fill(inbox, from: folder, cutShort: choice.hasSuffix("=cut-short"))
      } catch { assertionFailure(error.localizedDescription) }
      return inbox
    }
    private static func fill(_ inbox: ShareInbox, from folder: URL, cutShort: Bool) throws {
      let picture = SharedFile(name: "Checkout header.png", type: "public.png")
      let notes = SharedFile(name: "Release notes.txt", type: "public.plain-text")
      let clip = SharedFile(name: "Screen recording.mov", type: "com.apple.quicktime-movie")
      let share = try inbox.begin(
        text: "The logo sits too close to the total on small screens.",
        files: [picture, notes] + (cutShort ? [clip] : []))
      let drawing = folder.appending(path: "drawing")
      try header.write(to: drawing)
      try inbox.add(drawing, as: picture, to: share)
      let text = folder.appending(path: "text")
      try Data(String(repeating: "Checkout is faster.\n", count: 90).utf8).write(to: text)
      try inbox.add(text, as: notes, to: share)
      inbox.finish(share)
    }
    private static var header: Data {
      let size = CGSize(width: 600, height: 400)
      return UIGraphicsImageRenderer(size: size).pngData { context in
        UIColor(red: 0.93, green: 0.95, blue: 0.98, alpha: 1).setFill()
        context.fill(CGRect(origin: .zero, size: size))
        UIColor(red: 0.2, green: 0.35, blue: 0.85, alpha: 1).setFill()
        UIBezierPath(
          roundedRect: CGRect(x: 40, y: 40, width: 90, height: 90), cornerRadius: 24
        ).fill()
        UIColor(white: 0.25, alpha: 1).setFill()
        for (index, width) in [420.0, 520, 300].enumerated() {
          UIBezierPath(
            roundedRect: CGRect(x: 40, y: 180 + Double(index) * 60, width: width, height: 26),
            cornerRadius: 13
          ).fill()
        }
      }
    }
  }
#endif
