import SwiftUI
import ZuseCore

/// Above the composer: follow-ups waiting for the agent to finish. Each can go into the running
/// turn, back into the composer, or away.
struct QueuedMessages: View {
  @Bindable var workspace: WorkspaceModel
  /// A message went back into the composer.
  let edited: () -> Void
  private static let rowHeight: CGFloat = 46
  var body: some View {
    let messages = workspace.queuedMessages
    Group {
      if !messages.isEmpty {
        ScrollView {
          VStack(spacing: 0) {
            ForEach(messages) { message in
              row(message)
              if message.id != messages.last?.id {
                Divider().opacity(0.5).padding(.leading, 40)
              }
            }
          }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(CGFloat(messages.count), 3.5) * Self.rowHeight)
        .floatingGlass(radius: 20)
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("queued-messages")
        .transition(.opacity.combined(with: .offset(y: 8)))
      }
    }
    .animation(.easeOut(duration: 0.2), value: messages.map(\.id))
  }
  private func row(_ message: WorkspaceModel.QueuedMessage) -> some View {
    HStack(spacing: 4) {
      Button {
        guard let row = message.row else { return }
        Task {
          await workspace.rewrite(row)
          edited()
        }
      } label: {
        HStack(spacing: 10) {
          Image(systemName: workspace.queuePaused ? "pause.fill" : "clock")
            .font(.system(size: 14)).foregroundStyle(.secondary).frame(width: 18)
          VStack(alignment: .leading, spacing: 1) {
            Text(title(message)).font(.subheadline).lineLimit(1)
            if let wait = message.row?.waitText {
              Text(wait).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
            }
          }
          .contextMenu {
            if let wait = message.row?.waitText {
              Button("Copy reference") { NativePlatform.copy(wait) }
            }
          }
          Spacer(minLength: 0)
        }
        .frame(maxHeight: .infinity).contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      // Its files can't come back into the composer.
      .disabled(message.row == nil || message.files > 0 || busy(message) || locked(message))
      .accessibilityLabel("Queued: \(title(message))")
      .accessibilityHint("Edits it in the composer")
      if message.row == nil || busy(message) {
        ProgressView().controlSize(.small).frame(width: 44, height: 44)
      } else if let row = message.row {
        if let action = promotion(row) {
          Button(action == .steer ? "Steer" : "Send") {
            Task { await workspace.act(action, on: row) }
          }
          .font(.footnote.weight(.semibold)).buttonStyle(.plain)
          .padding(.horizontal, 12).frame(height: 30)
          .background(.primary.opacity(0.1), in: Capsule())
          .frame(height: 44).contentShape(Rectangle())
        }
        Button("Remove", systemImage: "xmark") {
          Task { await workspace.act(.remove, on: row) }
        }
        .labelStyle(.iconOnly).buttonStyle(.plain)
        .font(.system(size: 13, weight: .semibold)).foregroundStyle(.secondary)
        .frame(width: 40, height: 44).contentShape(Rectangle())
      }
    }
    .padding(.leading, 12).frame(height: Self.rowHeight)
    .disabled(workspace.connectionState != "Connected" && !workspace.isCloudChat)
  }
  private func title(_ message: WorkspaceModel.QueuedMessage) -> String {
    let text = message.text.trimmingCharacters(in: .whitespacesAndNewlines)
      .replacingOccurrences(of: "\n", with: " ")
    if !text.isEmpty { return text }
    return message.files == 1 ? "1 file" : "\(message.files) files"
  }
  private func busy(_ message: WorkspaceModel.QueuedMessage) -> Bool {
    message.row.map { workspace.actingOnQueue.contains($0.id) } ?? false
  }
  /// Someone is rewriting it on another device.
  private func locked(_ message: WorkspaceModel.QueuedMessage) -> Bool {
    message.row?.editing ?? false
  }
  /// How a message can skip the wait. Files can't go into a turn that is already running.
  private func promotion(_ row: MessageQueue.Row) -> QueueAction? {
    if row.editing { return nil }
    if workspace.transcript.activeTurnID == nil { return .send }
    return row.files == 0 ? .steer : nil
  }
}
