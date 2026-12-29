import SwiftUI
import UniformTypeIdentifiers
import ZuseCore

extension ComposerFile {
  /// Whether something being dragged is a picture or a file, rather than words or a link.
  nonisolated static func accepts(_ provider: NSItemProvider) -> Bool {
    if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier)
      || provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
    {
      return true
    }
    return provider.suggestedName != nil && droppedType(provider) != nil
      && !provider.hasItemConformingToTypeIdentifier(UTType.url.identifier)
  }
  /// The form of a dragged item to read: its picture in a format with a name, else its contents.
  nonisolated private static func droppedType(_ provider: NSItemProvider) -> UTType? {
    let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
    return types.first { $0.conforms(to: .image) && $0.preferredMIMEType != nil }
      ?? types.first { $0.conforms(to: .image) }
      ?? types.first { $0.conforms(to: .data) && !$0.conforms(to: .url) }
  }

  /// Starts reading what was dropped and returns the wait for it. A drop's items can't be asked
  /// for once the drop has ended, so call this before it does.
  @MainActor static func dropped(_ providers: [NSItemProvider])
    -> @MainActor () async throws -> [ComposerFile]
  {
    let reads = providers.enumerated().map { read($1, number: $0 + 1) }
    return {
      var files: [ComposerFile] = []
      for read in reads { files.append(try await read()) }
      return files
    }
  }
  @MainActor private static func read(_ provider: NSItemProvider, number: Int)
    -> @MainActor () async throws -> ComposerFile
  {
    let type = droppedType(provider)
    let (stream, output) = AsyncThrowingStream.makeStream(of: Data.self)
    let suggested = provider.suggestedName
    if let type {
      provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
        // The file is gone once this returns.
        output.finish(throwing: receive(url, error: error, into: output))
      }
    } else {
      _ = provider.loadObject(ofClass: URL.self) { url, error in
        let access = url?.startAccessingSecurityScopedResource() == true
        output.finish(throwing: receive(url, error: error, into: output))
        if access { url?.stopAccessingSecurityScopedResource() }
      }
    }
    return {
      for try await data in stream {
        return try await load(data, name: name(suggested, type: type, number: number), type: type)
      }
      throw ClientError("The dropped file couldn’t be read. Please try again.")
    }
  }
  nonisolated private static func receive(
    _ url: URL?, error: Error?, into output: AsyncThrowingStream<Data, Error>.Continuation
  ) -> Error? {
    guard let url else { return error }
    do {
      let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
      guard size <= Attachments.maximumBytes else {
        return ClientError("\(url.lastPathComponent) is too large. Files can be up to 100 MB.")
      }
      output.yield(try Data(contentsOf: url))
      return nil
    } catch { return error }
  }
  /// Dragged items often come with a name that lacks its extension, and photos with none.
  nonisolated private static func name(_ suggested: String?, type: UTType?, number: Int) -> String {
    let given = ((suggested ?? "") as NSString).lastPathComponent
    let stem =
      !given.isEmpty ? given : type?.conforms(to: .image) == true ? "Photo \(number)" : "File \(number)"
    guard let type, let ending = type.preferredFilenameExtension else { return stem }
    let written = (stem as NSString).pathExtension
    if written.isEmpty { return stem + "." + ending }
    // A photo named .heic may be handed over as a JPEG.
    guard type.conforms(to: .image), UTType(filenameExtension: written) != type else { return stem }
    return (stem as NSString).deletingPathExtension + "." + ending
  }
}

extension View {
  /// Takes pictures and files dragged onto this page and adds them to its message.
  func composerDrop(
    enabled: @escaping () -> Bool,
    add: @escaping (@escaping @MainActor () async throws -> [ComposerFile]) -> Void
  ) -> some View {
    modifier(ComposerDrop(enabled: enabled, add: add))
  }
}

private struct ComposerDrop: ViewModifier {
  let enabled: () -> Bool
  let add: (@escaping @MainActor () async throws -> [ComposerFile]) -> Void
  @State private var targeted = false
  func body(content: Content) -> some View {
    content
      .onDrop(
        of: [.item], delegate: ComposerDropDelegate(enabled: enabled, add: add, targeted: $targeted)
      )
      .overlay { if targeted { hint.transition(.opacity) } }
      .animation(.easeOut(duration: 0.15), value: targeted)
  }
  private var hint: some View {
    let shape = RoundedRectangle(cornerRadius: 24, style: .continuous)
    return shape.fill(AppTheme.accent.opacity(0.07))
      .overlay { shape.strokeBorder(AppTheme.accent.opacity(0.7), lineWidth: 2) }
      .overlay {
        Label("Drop to add", systemImage: "plus").font(.system(size: 15, weight: .medium))
          .lineLimit(1).fixedSize()
          .padding(.horizontal, 14).frame(height: 36).floatingGlass(radius: 18)
      }
      .padding(6).allowsHitTesting(false).accessibilityHidden(true)
  }
}

private struct ComposerDropDelegate: DropDelegate {
  let enabled: () -> Bool
  let add: (@escaping @MainActor () async throws -> [ComposerFile]) -> Void
  @Binding var targeted: Bool
  private func files(_ info: DropInfo) -> [NSItemProvider] {
    info.itemProviders(for: [.item]).filter(ComposerFile.accepts)
  }
  func validateDrop(info: DropInfo) -> Bool { enabled() && !files(info).isEmpty }
  func dropEntered(info: DropInfo) { targeted = true }
  func dropExited(info: DropInfo) { targeted = false }
  func dropUpdated(info: DropInfo) -> DropProposal? { DropProposal(operation: .copy) }
  func performDrop(info: DropInfo) -> Bool {
    targeted = false
    let files = files(info)
    guard enabled(), !files.isEmpty else { return false }
    add(ComposerFile.dropped(files))
    return true
  }
}
