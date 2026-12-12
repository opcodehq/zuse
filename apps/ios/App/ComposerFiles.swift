import ImageIO
import PhotosUI
import SwiftUI
import UniformTypeIdentifiers
import ZuseCore

/// A photo or file added to a message, read into memory and ready to upload.
struct ComposerFile: Identifiable, @unchecked Sendable {
  let id = UUID().uuidString
  let name: String
  let mimeType: String
  let data: Data
  var thumbnail: NativeImage?

  /// Longest side an agent looks at; bigger pictures only upload slower.
  nonisolated private static let maximumPixels = 2576
  /// Photos one pick adds at most.
  static let photoLimit = 10

  /// Reads a file's type from its name when `type` isn't known. Pictures in a format agents can't
  /// read (HEIC), or larger than they look at, become JPEGs.
  nonisolated static func load(_ data: Data, name: String, type: UTType? = nil) async throws
    -> ComposerFile
  {
    try await Task.detached(priority: .userInitiated) {
      guard !data.isEmpty else { throw ClientError("\(name) is empty.") }
      let stem = (name as NSString).deletingPathExtension
      let type = type ?? UTType(filenameExtension: (name as NSString).pathExtension)
      var file = ComposerFile(
        name: name, mimeType: type?.preferredMIMEType ?? "application/octet-stream", data: data)
      if type?.conforms(to: .image) == true,
        let source = CGImageSourceCreateWithData(
          data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
      {
        let readable: [UTType] = [.png, .jpeg, .gif, .webP]
        let keeps = type.map { type in readable.contains { type.conforms(to: $0) } } == true
        if !keeps || pixels(source) > maximumPixels, type?.conforms(to: .gif) != true,
          let jpeg = jpeg(source)
        {
          file = ComposerFile(name: stem + ".jpg", mimeType: "image/jpeg", data: jpeg)
        }
        file.thumbnail = image(source, side: 240).map(native)
      }
      // The computer or cloud the message goes to may take less, and says so then.
      guard file.data.count <= Attachments.maximumBytes else {
        throw ClientError("\(name) is too large. Files can be up to 100 MB.")
      }
      return file
    }.value
  }
  /// A file the user chose in Files.
  nonisolated static func load(_ url: URL) async throws -> ComposerFile {
    let access = url.startAccessingSecurityScopedResource()
    defer { if access { url.stopAccessingSecurityScopedResource() } }
    let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
    guard size <= Attachments.maximumBytes else {
      throw ClientError("\(url.lastPathComponent) is too large. Files can be up to 100 MB.")
    }
    let data = try await Task.detached(priority: .userInitiated) { try Data(contentsOf: url) }.value
    return try await load(data, name: url.lastPathComponent)
  }
  /// A photo picked from the library.
  static func load(_ photo: PhotosPickerItem, number: Int) async throws -> ComposerFile {
    guard let data = try await photo.loadTransferable(type: Data.self), !data.isEmpty else {
      throw ClientError("A photo couldn’t be read. Please choose it again.")
    }
    let type = photo.supportedContentTypes.first { $0.conforms(to: .image) } ?? .jpeg
    let name = "Photo \(number)." + (type.preferredFilenameExtension ?? "jpg")
    return try await load(data, name: name, type: type)
  }

  nonisolated private static func pixels(_ source: CGImageSource) -> Int {
    let values = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
    return max(
      values?[kCGImagePropertyPixelWidth] as? Int ?? 0,
      values?[kCGImagePropertyPixelHeight] as? Int ?? 0)
  }
  nonisolated private static func image(_ source: CGImageSource, side: Int) -> CGImage? {
    CGImageSourceCreateThumbnailAtIndex(
      source, 0,
      [
        kCGImageSourceCreateThumbnailFromImageAlways: true,
        kCGImageSourceCreateThumbnailWithTransform: true,
        kCGImageSourceThumbnailMaxPixelSize: side,
      ] as CFDictionary)
  }
  nonisolated private static func jpeg(_ source: CGImageSource) -> Data? {
    guard let image = image(source, side: min(maximumPixels, max(pixels(source), 1))) else {
      return nil
    }
    let data = NSMutableData()
    guard
      let output = CGImageDestinationCreateWithData(
        data, UTType.jpeg.identifier as CFString, 1, nil)
    else { return nil }
    CGImageDestinationAddImage(
      output, image, [kCGImageDestinationLossyCompressionQuality: 0.88] as CFDictionary)
    return CGImageDestinationFinalize(output) ? data as Data : nil
  }
  nonisolated private static func native(_ image: CGImage) -> NativeImage {
    #if os(macOS)
      NSImage(cgImage: image, size: .zero)
    #else
      UIImage(cgImage: image)
    #endif
  }
}

/// The files a message will carry, above its text.
struct ComposerFileStrip: View {
  @Binding var files: [ComposerFile]
  let editable: Bool
  var body: some View {
    ScrollView(.horizontal) {
      HStack(spacing: 8) {
        ForEach(files) { file in
          tile(file).overlay(alignment: .topTrailing) {
            if editable {
              Button {
                withAnimation(.snappy(duration: 0.2)) { files.removeAll { $0.id == file.id } }
              } label: {
                Image(systemName: "xmark").font(.system(size: 10, weight: .bold))
                  .foregroundStyle(.white).frame(width: 20, height: 20)
                  .background(.black.opacity(0.65), in: Circle())
                  .frame(width: 32, height: 32, alignment: .topTrailing)
                  .contentShape(Rectangle())
              }
              .buttonStyle(.plain).padding(4).accessibilityLabel("Remove \(file.name)")
            }
          }
        }
      }.padding(.horizontal, 6)
    }
    .scrollIndicators(.hidden)
  }
  @ViewBuilder private func tile(_ file: ComposerFile) -> some View {
    let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
    if let thumbnail = file.thumbnail {
      Image(nativeImage: thumbnail).resizable().scaledToFill().frame(width: 72, height: 72)
        .clipShape(shape)
        .overlay { shape.strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5) }
        .accessibilityElement().accessibilityLabel(file.name)
    } else {
      VStack(alignment: .leading, spacing: 6) {
        Image(systemName: "doc").font(.system(size: 17)).foregroundStyle(.secondary)
        Text(file.name).font(.caption).lineLimit(1).truncationMode(.middle)
      }
      .padding(.horizontal, 12).frame(width: 132, height: 72, alignment: .leading)
      .background(Color.primary.opacity(0.06), in: shape)
      .accessibilityElement(children: .combine)
    }
  }
}

/// The composer's "+" sheet: photos, camera and files, then any choices for this chat.
struct AddToMessageSheet<Rows: View>: View {
  /// Whether there are rows below the tiles, which need more room.
  var hasRows = false
  /// Gets a loader for what was picked; the sheet has closed by the time it finishes.
  let add: (@escaping @MainActor () async throws -> [ComposerFile]) -> Void
  @ViewBuilder let rows: Rows
  @Environment(\.dismiss) private var dismiss
  @State private var photos: [PhotosPickerItem] = []
  @State private var showPhotos = false
  @State private var showFiles = false
  @State private var showCamera = false
  @State private var cameraOff = false
  var body: some View {
    NavigationStack {
      List {
        Section {
          tiles.listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            .listRowSeparator(.hidden)
        }
        rows
      }
      .settingsList()
      .navigationTitle("Add to message").compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { SheetCloseButton { dismiss() } }
      }
    }
    .photosPicker(
      isPresented: $showPhotos, selection: $photos, maxSelectionCount: ComposerFile.photoLimit,
      matching: .images, preferredItemEncoding: .current
    )
    .fileImporter(
      isPresented: $showFiles, allowedContentTypes: [.item], allowsMultipleSelection: true
    ) { result in
      add {
        var files: [ComposerFile] = []
        for url in try result.get() { files.append(try await ComposerFile.load(url)) }
        return files
      }
      dismiss()
    }
    .onChange(of: photos) { _, picked in
      guard !picked.isEmpty else { return }
      add {
        var files: [ComposerFile] = []
        for (index, photo) in picked.enumerated() {
          files.append(try await ComposerFile.load(photo, number: index + 1))
        }
        return files
      }
      dismiss()
    }
    #if os(iOS)
      .fullScreenCover(isPresented: $showCamera) {
        CameraPicker { image in
          showCamera = false
          guard let image else { return }
          add {
            guard let data = image.jpegData(compressionQuality: 0.9) else {
              throw ClientError("The photo couldn’t be read. Please take it again.")
            }
            return [try await ComposerFile.load(data, name: "Camera photo.jpg", type: .jpeg)]
          }
          dismiss()
        }
        .ignoresSafeArea()
      }
      .alert("Camera access is off", isPresented: $cameraOff) {
        Button("Open Settings") {
          if let url = URL(string: UIApplication.openSettingsURLString) {
            UIApplication.shared.open(url)
          }
        }
        Button("Cancel", role: .cancel) {}
      } message: {
        Text("Turn on Camera for Zuse in Settings to take photos.")
      }
    #endif
    .nativeSheetSize(width: 420, height: hasRows ? 420 : 240)
    .presentationDetents(hasRows ? [.medium, .large] : [.height(210)])
    .presentationDragIndicator(.visible)
  }
  private var tiles: some View {
    HStack(spacing: 10) {
      Button {
        showPhotos = true
      } label: {
        AddTile(title: "Photos", icon: "photo.on.rectangle")
      }
      .accessibilityIdentifier("add-photos")
      #if os(iOS)
        Button {
          openCamera()
        } label: {
          AddTile(title: "Camera", icon: "camera")
        }
        .accessibilityIdentifier("add-camera")
      #endif
      Button {
        showFiles = true
      } label: {
        AddTile(title: "Files", icon: "folder")
      }
      .accessibilityIdentifier("add-files")
    }
    .buttonStyle(.plain)
  }
  #if os(iOS)
    private func openCamera() {
      guard UIImagePickerController.isSourceTypeAvailable(.camera) else { return }
      switch AVCaptureDevice.authorizationStatus(for: .video) {
      case .denied, .restricted: cameraOff = true
      default: showCamera = true
      }
    }
  #endif
}

private struct AddTile: View {
  let title: String
  let icon: String
  var body: some View {
    VStack(spacing: 8) {
      Image(systemName: icon).font(.system(size: 22)).frame(height: 26)
      Text(title).font(.subheadline)
    }
    .foregroundStyle(.primary)
    .frame(maxWidth: .infinity).frame(height: 92)
    .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    .contentShape(Rectangle())
  }
}

extension AddToMessageSheet where Rows == EmptyView {
  init(add: @escaping (@escaping @MainActor () async throws -> [ComposerFile]) -> Void) {
    self.init(add: add) { EmptyView() }
  }
}

#if os(iOS)
  import AVFoundation

  private struct CameraPicker: UIViewControllerRepresentable {
    let finish: (UIImage?) -> Void
    func makeCoordinator() -> Coordinator { Coordinator(finish) }
    func makeUIViewController(context: Context) -> UIImagePickerController {
      let controller = UIImagePickerController()
      controller.sourceType = .camera
      controller.delegate = context.coordinator
      return controller
    }
    func updateUIViewController(_ controller: UIImagePickerController, context: Context) {}
    final class Coordinator: NSObject, UIImagePickerControllerDelegate,
      UINavigationControllerDelegate
    {
      let finish: (UIImage?) -> Void
      init(_ finish: @escaping (UIImage?) -> Void) { self.finish = finish }
      func imagePickerController(
        _ picker: UIImagePickerController,
        didFinishPickingMediaWithInfo info: [UIImagePickerController.InfoKey: Any]
      ) { finish(info[.originalImage] as? UIImage) }
      func imagePickerControllerDidCancel(_ picker: UIImagePickerController) { finish(nil) }
    }
  }
#endif
