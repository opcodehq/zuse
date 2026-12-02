import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import ZuseCore

#if os(macOS)
  import AppKit
  import Quartz
#else
  import QuickLook
#endif

/// Thumbnails decoded once per attachment, shared by recycled transcript cells.
@MainActor private enum ThumbnailCache {
  static let images = NSCache<NSString, NativeImage>()
}

/// A file in a message: images as a thumbnail, other files as a pill. Tapping opens a preview.
struct AttachmentView: View {
  @Environment(\.openChatFile) private var openChatFile
  let attachment: TimelineAttachment
  let sessionID: String
  let rpc: RPCClient?
  /// A lone image gets more room than one in a row of several.
  var large = false
  @State private var preview: PreviewFile?
  @State private var previewTask: Task<Void, Never>?
  @State private var loading = false
  @State private var error: String?
  @State private var thumbnail: NativeImage?
  private struct PreviewFile: Identifiable {
    let id = UUID()
    let url: URL
  }
  private var side: CGFloat { large ? 200 : 104 }
  var body: some View {
    Button {
      if let openChatFile, rpc != nil {
        openChatFile(ChatFilePreviewTarget(path: attachment.id, attachment: true), attachment.name)
      } else {
        previewTask?.cancel()
        previewTask = Task { await open() }
      }
    } label: {
      if attachment.isImage {
        tile
      } else {
        pill
      }
    }
    .buttonStyle(.plain)
    .disabled((openChatFile == nil && loading) || (rpc == nil && thumbnail == nil))
    .accessibilityLabel(attachment.name)
    .accessibilityHint(error ?? "Opens a preview")
    // Restarts when the connection appears, so a tile loaded while offline fills in later.
    .task(id: "\(attachment.id)|\(rpc != nil)") { await loadThumbnail() }
    .onDisappear {
      previewTask?.cancel()
      cleanup()
    }
    .sheet(item: $preview, onDismiss: cleanup) { file in
      NavigationStack {
        FilePreview(url: file.url).ignoresSafeArea(edges: .bottom)
          .navigationTitle(attachment.name)
          .compactNavigationTitle()
          .toolbar {
            ToolbarItem(placement: .primaryAction) { ShareLink(item: file.url) }
            ToolbarItem(placement: .cancellationAction) { Button("Done") { preview = nil } }
          }
      }.nativeSheetSize(width: 640, height: 480)
    }
  }
  private var tile: some View {
    ZStack {
      RoundedRectangle(cornerRadius: 16, style: .continuous).fill(AppTheme.bubble)
      if let thumbnail {
        Image(nativeImage: thumbnail).resizable().scaledToFill()
      } else {
        VStack(spacing: 6) {
          if loading {
            ProgressView()
          } else {
            Image(systemName: error == nil ? "photo" : "exclamationmark.triangle")
              .font(.system(size: 22)).foregroundStyle(.secondary)
          }
          Text(attachment.name).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
            .padding(.horizontal, 8)
        }
      }
    }
    .frame(width: side, height: side)
    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    .overlay(
      RoundedRectangle(cornerRadius: 16, style: .continuous)
        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
    )
    .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
  }
  private var pill: some View {
    HStack(spacing: 8) {
      Group {
        if loading {
          ProgressView().controlSize(.small)
        } else {
          Image(systemName: error == nil ? "doc.text" : "exclamationmark.triangle")
            .font(.system(size: 14))
        }
      }.frame(width: 18).foregroundStyle(.secondary)
      Text(attachment.name).font(.system(size: 14)).lineLimit(1).truncationMode(.middle)
    }
    .padding(.horizontal, 12).frame(height: 36)
    .background(AppTheme.bubble, in: Capsule())
    .overlay(Capsule().strokeBorder(Color.primary.opacity(0.06), lineWidth: 1))
  }
  /// Host paths repeat across computers and chats, so the cache is keyed per chat too.
  private var cacheKey: NSString { "\(sessionID)|\(attachment.id)" as NSString }
  private func loadThumbnail() async {
    guard attachment.isImage, thumbnail == nil else { return }
    if let cached = ThumbnailCache.images.object(forKey: cacheKey) {
      thumbnail = cached
      return
    }
    #if DEBUG
      if let sample = PreviewImages.image(for: attachment.id) {
        thumbnail = sample
        return
      }
    #endif
    guard let rpc else { return }
    loading = true
    error = nil
    defer { loading = false }
    do {
      let (data, _, _) = try await Attachments.read(attachment.id, sessionID: sessionID, rpc: rpc)
      try Task.checkCancellation()
      // Decode and downsample off the main actor to the tile's pixel size: full-resolution
      // screenshots otherwise hitch the main thread and waste memory behind a 104–200pt tile.
      let maxPixel = Int(side * 3)
      let decoded = await Task.detached(priority: .userInitiated) {
        Self.downsample(data, maxPixel: maxPixel)
      }.value
      guard let image = decoded?.image else { return }
      ThumbnailCache.images.setObject(image, forKey: cacheKey)
      thumbnail = image
    } catch {
      self.error = error.localizedDescription
    }
  }
  /// Carries a decoded image across the actor boundary from the detached decode task.
  private struct DecodedImage: @unchecked Sendable { let image: NativeImage }
  nonisolated private static func downsample(_ data: Data, maxPixel: Int) -> DecodedImage? {
    guard
      let source = CGImageSourceCreateWithData(
        data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    else { return NativeImage(data: data).map(DecodedImage.init) }
    let options =
      [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: maxPixel,
      ] as CFDictionary
    guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options) else {
      return NativeImage(data: data).map(DecodedImage.init)
    }
    #if os(macOS)
      return DecodedImage(image: NSImage(cgImage: cgImage, size: .zero))
    #else
      return DecodedImage(image: UIImage(cgImage: cgImage))
    #endif
  }
  @State private var temporaryDirectory: URL?
  private func open() async {
    loading = true
    error = nil
    defer { loading = false }
    do {
      var data: Data
      var mime = attachment.mimeType
      if let rpc {
        (data, mime, _) = try await Attachments.read(attachment.id, sessionID: sessionID, rpc: rpc)
      } else if let thumbnail, let png = thumbnail.pngData() {
        data = png
        mime = "image/png"
      } else {
        return
      }
      try Task.checkCancellation()
      let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
        UUID().uuidString)
      try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
      // The name comes from the host: keep only its last component so it stays in `directory`.
      let name = (attachment.name as NSString).lastPathComponent
      let stem = (name as NSString).deletingPathExtension
      let named = (name as NSString).pathExtension
      let fileExtension =
        UTType(mimeType: mime)?.preferredFilenameExtension
        ?? (named.isEmpty ? "bin" : named)
      let file = directory.appendingPathComponent(
        stem.isEmpty || stem == "." || stem == ".." ? "Attachment" : stem
      ).appendingPathExtension(fileExtension)
      try data.write(to: file, options: [.atomic, .completeFileProtection])
      cleanup()
      temporaryDirectory = directory
      preview = PreviewFile(url: file)
    } catch { self.error = error.localizedDescription }
  }
  private func cleanup() {
    if let temporaryDirectory { try? FileManager.default.removeItem(at: temporaryDirectory) }
    temporaryDirectory = nil
  }
}

/// The preview lives in the chat deck. Removing the pane cancels its load and releases
/// temporary files; a retry always reads a fresh revision from the connected computer.
struct ChatFilePreviewPane: View {
  let target: ChatFilePreviewTarget
  let name: String
  let chatID: String
  let rpc: RPCClient?
  @State private var file: URL?
  @State private var directory: URL?
  @State private var image: NativeImage?
  @State private var text: String?
  @State private var error: String?
  @State private var attempt = 0
  @State private var generation = UUID()

  var body: some View {
    VStack(spacing: 0) {
      if let file {
        HStack {
          Text(name).font(.caption).foregroundStyle(.secondary).lineLimit(1)
          Spacer()
          ShareLink(item: file) { Label("Share", systemImage: "square.and.arrow.up") }
            .accessibilityLabel("Share file")
        }.padding(12)
        Group {
          if let image {
            GeometryReader { proxy in
              Image(nativeImage: image).resizable().scaledToFit()
                .frame(width: proxy.size.width, height: proxy.size.height)
                .accessibilityLabel(name)
                .accessibilityIdentifier("file-preview-image")
            }
          } else if let text {
            ScrollView {
              Text(text).font(.system(.subheadline, design: .monospaced))
                .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding()
            }
          } else {
            FilePreview(url: file).id(file)
          }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("file-preview-content")
      } else if let error {
        VStack(spacing: 14) {
          Image(systemName: "doc.badge.exclamationmark").font(.largeTitle).foregroundStyle(
            .secondary)
          Text(error).font(.subheadline).multilineTextAlignment(.center)
          Button("Retry") { attempt += 1 }.buttonStyle(.bordered)
        }.padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
      } else {
        ProgressView("Loading \(name)…").frame(maxWidth: .infinity, maxHeight: .infinity)
      }
    }
    .task(
      id:
        "\(target.identity)|\(rpc.map { String(describing: ObjectIdentifier($0)) } ?? "offline")|\(attempt)"
    ) {
      await load()
    }
    .onDisappear {
      generation = UUID()
      cleanup()
    }
  }

  @MainActor private func load() async {
    let token = UUID()
    generation = token
    cleanup()
    error = nil
    guard let rpc else {
      error = "Connect to your computer, then retry to preview this file."
      return
    }
    var pendingDirectory: URL?
    defer { if let pendingDirectory { try? FileManager.default.removeItem(at: pendingDirectory) } }
    do {
      let data: Data
      var mime = "application/octet-stream"
      if target.attachment {
        (data, mime, _) = try await Attachments.read(target.path, sessionID: chatID, rpc: rpc)
      } else {
        data = try await FilePreviews.read(target.path, chatID: chatID, rpc: rpc)
      }
      if data.starts(with: Data("%PDF-".utf8)) { mime = "application/pdf" }
      try Task.checkCancellation()
      guard generation == token else { return }
      let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
      pendingDirectory = folder
      try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
      let component = (name as NSString).lastPathComponent
      let safeName = component.isEmpty || component == "." || component == ".." ? "File" : component
      let fileName: String
      if let ext = UTType(mimeType: mime)?.preferredFilenameExtension,
        mime != "application/octet-stream"
      {
        fileName = (safeName as NSString).deletingPathExtension + "." + ext
      } else {
        fileName = safeName
      }
      let url = folder.appendingPathComponent(fileName)
      try data.write(to: url, options: [.atomic, .completeFileProtection])
      image = url.pathExtension.lowercased() == "pdf" ? nil : NativeImage(data: data)
      if image == nil, data.count <= 2 * 1024 * 1024, !data.contains(0),
        url.pathExtension.lowercased() != "pdf"
      {
        text = String(data: data, encoding: .utf8)
      }
      directory = folder
      file = url
      pendingDirectory = nil
    } catch {
      guard !Task.isCancelled, generation == token else { return }
      self.error = error.localizedDescription
    }
  }

  @MainActor private func cleanup() {
    file = nil
    image = nil
    text = nil
    if let directory { try? FileManager.default.removeItem(at: directory) }
    directory = nil
  }
}

#if os(macOS)
  extension NSImage {
    fileprivate func pngData() -> Data? {
      guard let tiff = tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff) else {
        return nil
      }
      return bitmap.representation(using: .png, properties: [:])
    }
  }
#endif

#if os(iOS)
  private struct FilePreview: UIViewControllerRepresentable {
    let url: URL
    func makeCoordinator() -> Coordinator { Coordinator(url) }
    func makeUIViewController(context: Context) -> QLPreviewController {
      let controller = QLPreviewController()
      controller.dataSource = context.coordinator
      return controller
    }
    func updateUIViewController(_ controller: QLPreviewController, context: Context) {}
    final class Coordinator: NSObject, QLPreviewControllerDataSource {
      let url: URL
      init(_ url: URL) { self.url = url }
      func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
      func previewController(_ controller: QLPreviewController, previewItemAt index: Int)
        -> QLPreviewItem
      { url as NSURL }
    }
  }

#else
  private struct FilePreview: NSViewRepresentable {
    let url: URL
    func makeNSView(context: Context) -> NSView {
      guard let view = QLPreviewView(frame: .zero, style: .normal) else {
        return NSTextField(
          wrappingLabelWithString: "Preview is unavailable. You can still share this file.")
      }
      view.autostarts = true
      view.previewItem = url as NSURL
      return view
    }
    func updateNSView(_ view: NSView, context: Context) {
      (view as? QLPreviewView)?.previewItem = url as NSURL
    }
    static func dismantleNSView(_ view: NSView, coordinator: ()) {
      (view as? QLPreviewView)?.close()
    }
  }
#endif
