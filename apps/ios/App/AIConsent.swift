import SwiftUI
import ZuseCore

#if os(macOS)
  import AppKit
#endif

/// Zuse's public pages, linked wherever the app asks for something.
enum ZusePages {
  static let privacy = URL(string: "https://www.zuse.sh/privacy")!
  static let terms = URL(string: "https://www.zuse.sh/terms")!
}

/// Whether what you write may go to the AI service behind the agent you pick. Asked the first
/// time something would be sent, and changed any time in Settings → Privacy.
@MainActor @Observable
final class AIConsent {
  static let shared = AIConsent()
  private static let key = "ai.sharing.allowed"
  var allowed: Bool {
    didSet { UserDefaults.standard.set(allowed, forKey: Self.key) }
  }
  /// Turned down since the app opened, so nothing already waiting asks again by itself.
  private(set) var declined = false
  private var asking: Task<Bool, Never>?
  private init() {
    var stored = UserDefaults.standard.bool(forKey: Self.key)
    #if DEBUG
      // Fixtures talk to no AI service; `--ai-consent-preview` still shows the question.
      let arguments = ProcessInfo.processInfo.arguments
      if arguments.contains("--ai-consent-preview") {
        stored = false
      } else if arguments.contains("--native-preview") || arguments.contains("--rpc-fixture") {
        stored = true
      }
    #endif
    allowed = stored
  }

  /// Asks unless already allowed. Two sends at once share one question.
  func request() async -> Bool {
    if allowed { return true }
    if let asking { return await asking.value }
    let task = Task { await AIConsentPrompt.present() }
    asking = task
    let answer = await task.value
    asking = nil
    declined = !answer
    if answer { allowed = true }
    return answer
  }
  /// `request`, for callers that report why nothing was sent.
  func require() async throws {
    guard await request() else {
      throw ClientError("To send this, allow sharing with AI services.")
    }
  }
}

extension InternAction {
  /// Carries something you wrote to an agent, or starts one working.
  var sharesWithAI: Bool {
    switch self {
    case .create, .configure, .delegate, .messageWorker, .decide, .writeFile, .restoreFile,
      .createIssue, .editIssue, .commentIssue, .askUser, .closeIssue:
      return true
    case .setStatus(let status): return status == .active
    case .lead(.setMode(let mode)): return mode != .off
    case .lead(.send): return true
    default: return false
    }
  }
}

private enum AIConsentText {
  static let title = "Share with AI services?"
  static let what =
    "Your messages, the photos and files you attach, and the code and files the agent reads."
  static let who =
    "The AI company behind the agent you choose, such as Anthropic, OpenAI, Google, xAI or Cursor. Each has its own privacy policy."
  static let why = "So the agent can read your request and do the work."
  static let change = "You can change this any time in Settings, under Privacy."
}

/// Puts the question over whatever is on screen, sheets included.
@MainActor private enum AIConsentPrompt {
  static func present() async -> Bool {
    #if os(macOS)
      let alert = NSAlert()
      alert.messageText = AIConsentText.title
      alert.informativeText =
        "What is shared: \(AIConsentText.what)\n\nWho gets it: \(AIConsentText.who)\n\n\(AIConsentText.change)"
      alert.addButton(withTitle: "Allow")
      alert.addButton(withTitle: "Don’t Allow")
      return alert.runModal() == .alertFirstButtonReturn
    #else
      guard
        var top = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene })
          .flatMap(\.windows).first(where: \.isKeyWindow)?.rootViewController
      else { return false }
      while let next = top.presentedViewController, !next.isBeingDismissed { top = next }
      return await withCheckedContinuation { continuation in
        let host = UIHostingController(rootView: AnyView(EmptyView()))
        host.rootView = AnyView(
          AIConsentSheet { [weak host] answer in
            guard let host else { return continuation.resume(returning: answer) }
            host.dismiss(animated: true) { continuation.resume(returning: answer) }
          })
        // Only its two buttons close it, so the question always gets an answer.
        host.isModalInPresentation = true
        host.modalPresentationStyle = .pageSheet
        if let sheet = host.sheetPresentationController {
          sheet.detents = [.large()]
          if top.traitCollection.verticalSizeClass == .regular {
            sheet.detents = [
              .custom { context in min(690, context.maximumDetentValue) }, .large(),
            ]
          }
        }
        top.present(host, animated: true)
      }
    #endif
  }
}

private struct AIConsentSheet: View {
  let answer: (Bool) -> Void
  @State private var answered = false
  var body: some View {
    VStack(spacing: 0) {
      ScrollView {
        VStack(alignment: .leading, spacing: 20) {
          Image(systemName: "sparkles").font(.system(size: 30, weight: .medium))
            .accessibilityHidden(true)
          Text(AIConsentText.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
          point("What is shared", AIConsentText.what)
          point("Who gets it", AIConsentText.who)
          point("Why", AIConsentText.why)
          VStack(alignment: .leading, spacing: 8) {
            Text(AIConsentText.change)
            Link("Privacy policy", destination: ZusePages.privacy).underline()
          }
          .font(.footnote).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 24).padding(.top, 32).padding(.bottom, 16)
      }
      .scrollBounceBehavior(.basedOnSize)
      VStack(spacing: 10) {
        Button {
          finish(true)
        } label: {
          Text("Allow").font(.body.weight(.semibold)).frame(maxWidth: .infinity).frame(height: 30)
        }
        .brandProminentButton()
        .accessibilityIdentifier("ai-consent-allow")
        Button {
          finish(false)
        } label: {
          Text("Don’t allow").font(.body).frame(maxWidth: .infinity).frame(height: 30)
        }
        .buttonStyle(.bordered)
        .accessibilityIdentifier("ai-consent-decline")
      }
      .controlSize(.large).buttonBorderShape(.capsule).disabled(answered)
      .padding(.horizontal, 24).padding(.top, 8).padding(.bottom, 16)
    }
    .tint(.primary)
  }
  private func point(_ title: String, _ detail: String) -> some View {
    VStack(alignment: .leading, spacing: 3) {
      Text(title).font(.body.weight(.semibold))
      Text(detail).font(.body).foregroundStyle(.secondary)
    }
    .fixedSize(horizontal: false, vertical: true)
    .accessibilityElement(children: .combine)
  }
  private func finish(_ value: Bool) {
    guard !answered else { return }
    answered = true
    answer(value)
  }
}

/// What leaves the device, and Zuse's policies.
struct PrivacySettingsView: View {
  @Bindable private var consent = AIConsent.shared
  @Environment(\.openURL) private var openURL
  var body: some View {
    List {
      Section {
        Toggle("Share with AI services", isOn: $consent.allowed)
          .tint(AppTheme.accent)
          .accessibilityIdentifier("privacy-ai-sharing")
      } footer: {
        Text(
          "\(AIConsentText.what) They go to the AI company behind the agent you choose. When this is off, Zuse asks before sending anything from this device. Chats already running on a computer keep going."
        )
      }
      Section {
        link("Privacy policy", icon: "hand.raised", to: ZusePages.privacy)
        link("Terms of service", icon: "doc.text", to: ZusePages.terms)
      }
    }
    .settingsList()
    .navigationTitle("Privacy").compactNavigationTitle()
  }
  private func link(_ title: String, icon: String, to url: URL) -> some View {
    Button {
      openURL(url)
    } label: {
      SettingsRow(title: title, icon: icon)
    }
    .accessibilityAddTraits(.isLink)
  }
}

/// What deleting the account removes, and the button that does it.
struct DeleteAccountView: View {
  let workspace: WorkspaceModel
  let deleted: () -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var confirming = false
  @State private var deleting = false
  @State private var failure: String?
  @State private var impacts: [AccountDeletionWorkspace]?
  @State private var workspaceToDelete: AccountDeletionWorkspace?
  @State private var confirmingWorkspace = false
  @State private var deletionKey = UUID().uuidString
  var body: some View {
    NavigationStack {
      List {
        Section {
          Text(
            "This permanently deletes your Zuse account\(workspace.account.email.map { " (\($0))" } ?? ""). It can’t be undone."
          )
        }
        Section("What is deleted") {
          SettingsRow(
            title: "Cloud chats and computers",
            subtitle: "Including code that hasn’t been pushed.", icon: "cloud", subtitleLines: nil)
          SettingsRow(
            title: "Your subscription",
            subtitle: "Ends right away. Remaining time and credits are lost.",
            icon: "creditcard", subtitleLines: nil)
          SettingsRow(
            title: "Sign-in and connections",
            subtitle: "Your account, linked computers, GitHub, Slack and other apps.",
            icon: "person.crop.circle", subtitleLines: nil)
        }
        Section("What stays") {
          SettingsRow(
            title: "Your own computers",
            subtitle: "Projects and chats on them aren’t touched.", icon: "laptopcomputer",
            subtitleLines: nil)
          SettingsRow(
            title: "Payment records",
            subtitle: "Receipts and usage, kept for tax.", icon: "doc.plaintext",
            subtitleLines: nil)
        }
        if let impacts {
          ForEach(impacts) { impact in
            Section("Workspace \(impact.id)") {
              if impact.blocksDeletion {
                Text(
                  "Make someone else an owner or delete this workspace before deleting your account."
                )
                NavigationLink("Workspace members") {
                  AccountDeletionMembers(client: workspace.cloud.inWorkspace(impact.id)) {
                    await refreshImpacts()
                  }
                }
                if impact.canDeleteWorkspace {
                  Button("Delete workspace", role: .destructive) {
                    workspaceToDelete = impact
                    deletionKey = UUID().uuidString
                    confirmingWorkspace = true
                  }
                  .disabled(deleting)
                }
              } else {
                Text("You’re the only member. This workspace will be deleted with your account.")
              }
            }
          }
        }
        Section {
          Button(role: .destructive) {
            confirming = true
          } label: {
            Text(deleting ? "Deleting…" : "Delete account").frame(maxWidth: .infinity)
          }
          .disabled(deleting || impacts?.contains(where: \.blocksDeletion) != false)
          .accessibilityIdentifier("delete-account-confirm")
        } footer: {
          if let failure { Text(failure).foregroundStyle(.red) }
        }
        if impacts == nil && failure != nil {
          Button("Try again") { Task { await refreshImpacts() } }
        }
      }
      .settingsList()
      .navigationTitle("Delete account").compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .sheetClose) {
          SheetCloseButton { dismiss() }.disabled(deleting)
        }
      }
      .alert("Delete your account?", isPresented: $confirming) {
        Button("Cancel", role: .cancel) {}
        Button("Delete account", role: .destructive) { delete() }
      } message: {
        Text("Everything in it is deleted for good.")
      }
      .alert("Delete workspace?", isPresented: $confirmingWorkspace, presenting: workspaceToDelete)
      { impact in
        Button("Cancel", role: .cancel) {}
        Button("Delete workspace", role: .destructive) { deleteWorkspace(impact) }
      } message: { _ in
        Text("This removes the workspace’s data for everyone and cancels its subscription.")
      }
      .task { await refreshImpacts() }
    }
    .interactiveDismissDisabled(deleting)
    .nativeSheetSize(width: 440, height: 560)
  }
  private func delete() {
    guard !deleting else { return }
    deleting = true
    failure = nil
    Task {
      defer { deleting = false }
      do {
        try await workspace.deleteAccount()
        deleted()
        dismiss()
      } catch {
        if (error as? ClientError)?.code == "workspace_transfer_ownership_required" {
          await refreshImpacts()
        } else {
          failure = error.localizedDescription
        }
      }
    }
  }

  private func refreshImpacts() async {
    failure = nil
    do {
      impacts = try await workspace.cloud.accountDeletionWorkspaces()
    } catch {
      impacts = nil
      failure = error.localizedDescription
    }
  }

  private func deleteWorkspace(_ impact: AccountDeletionWorkspace) {
    guard !deleting else { return }
    deleting = true
    let key = deletionKey
    Task {
      defer { deleting = false }
      do {
        _ = try await workspace.cloud.inWorkspace(impact.id).request(
          "/v1/workspace/deletion", method: "POST",
          body: .object([
            "idempotencyKey": .string(key),
            "reason": .string("Owner requested deletion from account settings"),
            "confirmWorkspaceId": .string(impact.id),
          ]))
        await refreshImpacts()
      } catch {
        if (error as? ClientError)?.code == "workspace_deletion_already_requested" {
          await refreshImpacts()
        } else {
          failure = error.localizedDescription
        }
      }
    }
  }
}

private struct AccountDeletionMembers: View {
  let client: CloudClient
  let updated: () async -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var members: [Member] = []
  @State private var pending: Member?
  @State private var confirming = false
  @State private var busy = false
  @State private var failure: String?

  private struct Member: Identifiable {
    let id: String
    let name: String
    let email: String?
  }

  var body: some View {
    List {
      ForEach(members) { member in
        Button {
          pending = member
          confirming = true
        } label: {
          SettingsRow(title: member.name, subtitle: member.email, icon: "person")
        }
        .disabled(busy)
      }
      if let failure { Text(failure).foregroundStyle(.red) }
    }
    .settingsList()
    .navigationTitle("Workspace members").compactNavigationTitle()
    .task {
      do {
        let response = try await client.request("/v1/workspace/members")
        members = response["members"].array.compactMap { row in
          guard row["status"].string == "active", row["role"].string != "owner",
            let id = row["id"].string, let name = row["displayName"].string
          else { return nil }
          return Member(id: id, name: name, email: row["email"].string)
        }
      } catch {
        failure = error.localizedDescription
      }
    }
    .alert("Make workspace owner?", isPresented: $confirming, presenting: pending) { member in
      Button("Cancel", role: .cancel) {}
      Button("Make owner") { promote(member) }
    } message: { member in
      Text("\(member.name) will be able to manage members, billing and workspace deletion.")
    }
  }

  private func promote(_ member: Member) {
    busy = true
    failure = nil
    Task {
      defer { busy = false }
      do {
        let path = "/v1/workspace/members/update"
        let change: [String: JSONValue] = [
          "membershipId": .string(member.id), "role": .string("owner"),
        ]
        let preview = try await client.request(
          path, method: "POST",
          body: .object(change.merging(["previewOnly": .bool(true)]) { _, new in new }))
        guard let fingerprint = preview["previewFingerprint"].string else {
          throw ClientError("The membership change could not be confirmed.")
        }
        guard preview["preview"]["seatChargeMicros"].int == 0 else {
          throw ClientError(
            "Review the seat charge in Workspace settings before making this member an owner.")
        }
        _ = try await client.request(
          path, method: "POST",
          body: .object(
            change.merging(["expectedPreview": .string(fingerprint)]) { _, new in new }))
        await updated()
        dismiss()
      } catch {
        failure = error.localizedDescription
      }
    }
  }
}
