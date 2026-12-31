import ImageIO
import SwiftUI
import ZuseCore

/// The chat a row belongs to, for what it reads from the chat's computer.
struct ChatFiles {
  let chatID: String
  let rpc: RPCClient?
  var resize: RowResize?
  /// An agent's own conversation reads through the chat that started it.
  init(sessionID: String, rpc: RPCClient?, resize: RowResize? = nil) {
    chatID = sessionID.range(of: "--sub--").map { String(sessionID[..<$0.lowerBound]) } ?? sessionID
    self.rpc = rpc
    self.resize = resize
  }
}

extension EnvironmentValues {
  @Entry var chatFiles: ChatFiles?
}

extension View {
  /// Has the row measured again when this changes height by itself. Only the Mac's list needs it.
  func remeasuresRow(_ files: ChatFiles?) -> some View {
    #if os(macOS)
      onGeometryChange(for: CGFloat.self) {
        $0.size.height
      } action: { _ in
        files?.resize?({})
      }
    #else
      self
    #endif
  }

  /// Says when this comes on screen and leaves it.
  func onSeen(_ changed: @escaping (Bool) -> Void) -> some View { modifier(Seen(changed: changed)) }
}

private struct Seen: ViewModifier {
  let changed: (Bool) -> Void
  #if os(iOS)
    // Every row of the page is in the view tree, so appearing alone says little.
    @State private var visible = false
    @State private var appeared = false
    func body(content: Content) -> some View {
      content
        .onScrollVisibilityChange(threshold: 0.01) { visible = $0 }
        .onAppear { appeared = true }
        .onDisappear {
          appeared = false
          changed(false)
        }
        .onChange(of: visible && appeared) { _, seen in changed(seen) }
    }
  #else
    func body(content: Content) -> some View {
      content.onAppear { changed(true) }.onDisappear { changed(false) }
    }
  #endif
}

/// Decodes pictures off the main actor, no larger than they are shown.
enum PictureDecoder {
  /// Carries a decoded image across the actor boundary from the detached decode task.
  struct Decoded: @unchecked Sendable { let image: NativeImage }

  static func decode(_ data: Data, maxPixel: Int) async -> Decoded? {
    await Task.detached(priority: .userInitiated) { downsample(data, maxPixel: maxPixel) }.value
  }

  private static func downsample(_ data: Data, maxPixel: Int) -> Decoded? {
    guard
      let source = CGImageSourceCreateWithData(
        data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
    else { return NativeImage(data: data).map(Decoded.init) }
    let options =
      [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceShouldCacheImmediately: true,
        kCGImageSourceThumbnailMaxPixelSize: maxPixel,
      ] as CFDictionary
    guard let cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options) else {
      return NativeImage(data: data).map(Decoded.init)
    }
    #if os(macOS)
      return Decoded(image: NSImage(cgImage: cgImage, size: .zero))
    #else
      return Decoded(image: UIImage(cgImage: cgImage))
    #endif
  }
}

/// Pictures in replies decoded lately, shared by the rows of every chat.
@MainActor private enum PictureCache {
  static let images: NSCache<NSString, NativeImage> = {
    let cache = NSCache<NSString, NativeImage>()
    cache.totalCostLimit = 64 * 1024 * 1024
    return cache
  }()
}

/// Reads a picture on the chat's computer, once for every place that draws it.
@MainActor enum ChatPicture {
  private static let longest = 2048

  private static func key(_ path: String, attached: Bool, files: ChatFiles?) -> NSString {
    "\(files?.chatID ?? "")|\(attached)|\(path)" as NSString
  }
  static func kept(_ path: String, attached: Bool, files: ChatFiles?) -> NativeImage? {
    if let cached = PictureCache.images.object(
      forKey: key(path, attached: attached, files: files))
    {
      return cached
    }
    #if DEBUG
      return PreviewImages.image(for: path)
    #else
      return nil
    #endif
  }
  static func read(_ path: String, attached: Bool, files: ChatFiles?) async throws -> NativeImage {
    guard let files, let rpc = files.rpc else {
      throw ClientError("Shown once your computer is connected")
    }
    let data =
      attached
      ? try await Attachments.read(path, sessionID: files.chatID, rpc: rpc).0
      : try await FilePreviews.read(path, chatID: files.chatID, rpc: rpc)
    let decoded = await PictureDecoder.decode(data, maxPixel: longest)
    try Task.checkCancellation()
    guard let decoded = decoded?.image else {
      throw ClientError("This picture's format can't be shown here.")
    }
    PictureCache.images.setObject(
      decoded, forKey: key(path, attached: attached, files: files),
      cost: Int(decoded.size.width * decoded.size.height * 4))
    return decoded
  }
}

/// A picture on the chat's computer, at its own proportions: as wide as the column allows, never
/// wider than its pixels or taller than `tallest`. One that isn't here yet keeps a line's height.
struct InlinePicture: View {
  @Environment(\.chatFiles) private var files
  @Environment(\.openChatFile) private var openChatFile
  let path: String
  let name: String
  /// Kept with the chat's attachments rather than in its folder.
  var attached = false
  var tallest: CGFloat = 420
  var radius: CGFloat = 12
  @State private var image: NativeImage?
  @State private var error: String?
  @State private var attempt = 0

  private struct Load: Equatable {
    let key: String
    let rpc: ObjectIdentifier?
    let attempt: Int
  }
  private var key: String { "\(files?.chatID ?? "")|\(attached)|\(path)" }

  var body: some View {
    content
      .remeasuresRow(files)
      .task(id: Load(key: key, rpc: files?.rpc.map(ObjectIdentifier.init), attempt: attempt)) {
        await load()
      }
  }

  @ViewBuilder private var content: some View {
    if let image, image.size.width > 0, image.size.height > 0 {
      let width = min(image.size.width, tallest * image.size.width / image.size.height)
      let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
      Button {
        openChatFile?(
          ChatFilePreviewTarget(path: path, attachment: attached),
          (path as NSString).lastPathComponent)
      } label: {
        Image(nativeImage: image).resizable()
          .aspectRatio(image.size.width / image.size.height, contentMode: .fit)
          .frame(idealWidth: width, maxWidth: width)
          .clipShape(shape)
          .overlay(shape.strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
          .contentShape(shape)
      }
      .buttonStyle(.plain)
      .allowsHitTesting(openChatFile != nil && files?.rpc != nil)
      .accessibilityLabel(name.isEmpty ? "Picture" : name)
      .accessibilityHint("Opens it larger")
    } else {
      MediaRow(
        icon: "photo", title: name.isEmpty ? "Picture" : name, detail: error, busy: error == nil,
        action: error != nil && files?.rpc != nil ? "Retry" : nil
      ) {
        attempt += 1
      }
    }
  }

  private func load() async {
    image = ChatPicture.kept(path, attached: attached, files: files)
    guard image == nil else { return }
    error = nil
    do {
      image = try await ChatPicture.read(path, attached: attached, files: files)
    } catch {
      if !Task.isCancelled { self.error = error.localizedDescription }
    }
  }
}

/// A picture on the web. Loading it would tell its site who is reading, so it only opens on a tap.
struct RemotePicture: View {
  @Environment(\.openURL) private var openURL
  let address: String
  let name: String
  var body: some View {
    let url = URL(string: address)
    MediaRow(
      icon: "photo", title: name.isEmpty ? "Picture" : name, detail: url?.host(), opens: url != nil,
      tap: url.map { url in { openURL(url) } })
  }
}

/// One line standing in for something that isn't drawn: what it is, why, and what a tap does.
struct MediaRow: View {
  let icon: String
  let title: String
  var detail: String?
  var busy = false
  /// Leaves the app when tapped.
  var opens = false
  /// Without one, a row with neither `opens` nor `action` only says something.
  var action: String?
  var tap: (() -> Void)?
  var body: some View {
    if let tap, opens || action != nil {
      Button(action: tap) { row }.buttonStyle(.plain)
    } else {
      row.accessibilityElement(children: .combine)
    }
  }
  private var row: some View {
    HStack(spacing: 10) {
      Group {
        if busy {
          ProgressView().controlSize(.small)
        } else {
          Image(systemName: icon).font(.system(size: 15)).foregroundStyle(.secondary)
        }
      }.frame(width: 20)
      VStack(alignment: .leading, spacing: 2) {
        Text(title).font(.system(size: 15)).lineLimit(1)
        if let detail, !detail.isEmpty {
          Text(detail).font(.system(size: 13)).foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
        }
      }
      .frame(maxWidth: .infinity, alignment: .leading)
      if let action {
        Text(action).font(.system(size: 14, weight: .medium)).foregroundStyle(AppTheme.accent)
      }
      if opens {
        Image(systemName: "arrow.up.right").font(.system(size: 12, weight: .semibold))
          .foregroundStyle(.secondary)
      }
    }
    .multilineTextAlignment(.leading)
    .padding(12)
    .background(AppTheme.bubble, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
  }
}
