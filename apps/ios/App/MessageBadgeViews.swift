import SwiftUI
import ZuseCore

extension Notification.Name {
  /// Posted with a chat's id by a message another chat sent; handled by `WorkspaceView`.
  static let nativeOpenChat = Notification.Name("sh.zuse.native.open-chat")
}

/// Above a message: who sent it when that wasn't you, and what it carries for the agent.
struct MessageBadgeRow: View {
  let user: TimelineUser
  @Environment(\.openURL) private var openURL
  @State private var opened: Opened?
  private struct Opened: Identifiable {
    let id: Int
    let badge: MessageBadge
  }
  static func shows(_ user: TimelineUser) -> Bool {
    user.sender != nil || user.origin != nil || !user.badges.isEmpty
  }
  var body: some View {
    WrappingRow(spacing: 6, trailing: true) {
      if let origin = user.origin {
        pill(
          origin.label, icon: origin.service == .github ? AppIcon.pullRequest : "number",
          hint: "Opens it on GitHub",
          action: origin.url.flatMap(URL.init(string:)).map { url in { openURL(url) } })
      } else if let sender = user.sender {
        pill(
          sender, icon: "bubble.left.and.bubble.right", hint: "Opens the chat that sent this",
          action: user.senderChatID.map { id in
            { NotificationCenter.default.post(name: .nativeOpenChat, object: id) }
          })
      }
      ForEach(Array(user.badges.enumerated()), id: \.offset) { index, badge in
        pill(
          badge.label, icon: badge.icon, hint: "Shows what the agent was given",
          action: badge.body.isEmpty ? nil : { opened = Opened(id: index, badge: badge) })
      }
    }
    .sheet(item: $opened) { MessageBadgeSheet(badge: $0.badge) }
  }

  @ViewBuilder private func pill(
    _ label: String, icon: String, hint: String, action: (() -> Void)?
  ) -> some View {
    let content = HStack(spacing: 6) {
      AppIcon(name: icon, size: 11.5, weight: .medium).foregroundStyle(.secondary)
      Text(label).font(.system(size: TextSize.small, weight: .medium)).lineLimit(1)
    }
    .padding(.horizontal, 10).frame(height: 28)
    .background(Color.primary.opacity(0.05), in: Capsule())
    .overlay { Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 0.5) }
    if let action {
      Button(action: action) { content.contentShape(Capsule()) }
        .buttonStyle(.plain).accessibilityHint(hint)
    } else {
      content.accessibilityElement(children: .combine)
    }
  }
}

private struct MessageBadgeSheet: View {
  let badge: MessageBadge
  @Environment(\.dismiss) private var dismiss
  var body: some View {
    NavigationStack {
      ScrollView {
        PullRequestMarkdownText(markdown: badge.body, size: 15.5)
          .padding(.horizontal, 20).padding(.vertical, 12)
      }
      .navigationTitle(badge.label).compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } }
      }
    }
    .pullRequestLinks()
    #if os(iOS)
      .presentationDetents([.medium, .large])
    #endif
    .nativeSheetSize(width: 520, height: 560)
  }
}

extension MessageBadge {
  fileprivate var icon: String {
    switch kind {
    case .pullRequest: AppIcon.pullRequest
    case .context: "text.alignleft"
    case .comments: "text.bubble"
    }
  }
}
