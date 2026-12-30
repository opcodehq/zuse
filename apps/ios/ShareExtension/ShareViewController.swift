import SwiftUI
import UIKit
import ZuseShare

/// Takes what another app shares, keeps it where Zuse finds it, and opens Zuse to pick a chat.
/// It does nothing else, so it stays quick and small.
@objc(ShareViewController)
final class ShareViewController: UIViewController {
  private let status = ShareStatus()
  private var work: Task<Void, Never>?
  /// Takes back what was kept so far.
  private var undo: (() -> Void)?

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .clear
    let card = UIHostingController(
      rootView: ShareCard(status: status, cancel: { [weak self] in self?.cancel() }) {
        [weak self] in self?.close()
      })
    card.view.backgroundColor = .clear
    addChild(card)
    card.view.frame = view.bounds
    card.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    view.addSubview(card.view)
    card.didMove(toParent: self)
    work = Task { await receive() }
  }

  private func receive() async {
    let items = extensionContext?.inputItems as? [NSExtensionItem] ?? []
    let content = await SharedContent(items)
    guard !Task.isCancelled else { return }
    guard !content.isEmpty else {
      status.phase = .failed("There is nothing here that Zuse can take.")
      return
    }
    guard let inbox = ShareInbox.shared else {
      status.phase = .failed("Zuse can’t reach its storage. Reinstall Zuse and share it again.")
      return
    }
    do {
      let share = try inbox.begin(text: content.text, files: content.files.map(\.file))
      undo = { inbox.remove(share.id) }
      let beat = Task {
        while !Task.isCancelled {
          inbox.keepArriving(share)
          try? await Task.sleep(for: .seconds(5))
        }
      }
      for (index, item) in content.files.enumerated() where !Task.isCancelled {
        status.phase = .adding(index, of: content.files.count)
        // Zuse says which files didn't get here.
        try? await item.copy { try inbox.add($0, as: item.file, to: share) }
      }
      beat.cancel()
      guard !Task.isCancelled else { return }
      inbox.finish(share)
      status.phase = .opening
      // The card says so when iOS leaves opening Zuse to the person.
      try? await Task.sleep(for: .seconds(2))
      if status.phase == .opening { status.phase = .saved }
    } catch {
      status.phase = .failed("It couldn’t be saved. Free up some space and share it again.")
    }
  }
  private func cancel() {
    work?.cancel()
    undo?()
    extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
  }
  private func close() { extensionContext?.completeRequest(returningItems: nil) }
}

@MainActor @Observable final class ShareStatus {
  enum Phase: Equatable {
    case adding(Int, of: Int)
    /// Kept, and Zuse is asked to come forward.
    case opening
    /// Kept, but Zuse didn't come forward.
    case saved
    case failed(String)
  }
  var phase = Phase.adding(0, of: 0)
}

private struct ShareCard: View {
  let status: ShareStatus
  let cancel: () -> Void
  let done: () -> Void
  /// Text and small files are gone before a card would be worth reading.
  @State private var shown = false
  @Environment(\.openURL) private var openURL
  var body: some View {
    ZStack {
      if shown || !busy {
        Color.black.opacity(0.25).ignoresSafeArea()
        VStack(spacing: 14) {
          content
          Button(adding ? "Cancel" : "Done") { if adding { cancel() } else { done() } }
            .disabled(status.phase == .opening)
            .font(.body.weight(.medium)).frame(maxWidth: .infinity, minHeight: 44)
            .background(.quaternary, in: Capsule())
        }
        .buttonStyle(.plain)
        .padding(20).frame(maxWidth: 300)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .transition(.opacity)
      }
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .animation(.easeOut(duration: 0.2), value: shown)
    .task {
      try? await Task.sleep(for: .milliseconds(400))
      shown = true
    }
    .onChange(of: status.phase) { _, phase in
      guard phase == .opening else { return }
      openURL(ShareInbox.link) { opened in
        if opened { done() } else { status.phase = .saved }
      }
    }
  }
  private var busy: Bool { adding || status.phase == .opening }
  private var adding: Bool {
    if case .adding = status.phase { return true }
    return false
  }
  @ViewBuilder private var content: some View {
    switch status.phase {
    case .adding(let index, let count):
      ProgressView()
      Text(count > 1 ? "Adding \(index + 1) of \(count) to Zuse" : "Adding to Zuse")
        .font(.headline)
    case .opening:
      ProgressView()
      Text("Opening Zuse").font(.headline)
    case .saved:
      Image(systemName: "checkmark.circle").font(.title2).foregroundStyle(.secondary)
      Text("Saved to Zuse").font(.headline)
      Text("Open Zuse to choose a chat.").font(.subheadline).foregroundStyle(.secondary)
    case .failed(let reason):
      Image(systemName: "exclamationmark.triangle").font(.title2).foregroundStyle(.secondary)
      Text(reason).font(.subheadline).multilineTextAlignment(.center)
    }
  }
}
