import SwiftUI
import ZuseCore

/// Live status summary shared by Tailscale rows in More, Computers, and TailscaleSettingsView.
enum TailscaleStatusSummary {
  static func state(enabled: Bool, status: TailnetStatus) -> ComputerState {
    guard enabled else { return .idle }
    if status.isRunning { return .connected }
    if status.error != nil { return .unreachable }
    return .connecting
  }

  static func rowText(enabled: Bool, status: TailnetStatus) -> String {
    guard enabled else { return "Off" }
    if status.isRunning {
      return status.dnsName ?? status.ips.first ?? "Connected"
    }
    if status.needsLogin { return "Sign in" }
    if status.state == "needs_approval" { return "Approval needed" }
    return "Connecting…"
  }

  static func badgeText(enabled: Bool, status: TailnetStatus) -> String {
    guard enabled else { return "Off" }
    if status.isRunning { return "Connected" }
    if status.needsLogin { return "Sign in required" }
    if status.state == "needs_approval" { return "Waiting for approval" }
    return "Connecting…"
  }
}

/// Compact live status indicator for Tailscale rows in More and Computers.
struct TailscaleStatusBadge: View {
  @State private var enabled = TailnetManager.shared.enabled
  @State private var status = TailnetManager.shared.status()

  var body: some View {
    HStack(spacing: 6) {
      if enabled {
        ComputerStatusDot(
          state: TailscaleStatusSummary.state(enabled: enabled, status: status), size: 7)
      }
      Text(TailscaleStatusSummary.rowText(enabled: enabled, status: status))
        .foregroundStyle(enabled && status.needsLogin ? Color.orange : Color.secondary)
        .lineLimit(1)
    }
    .task {
      while !Task.isCancelled {
        enabled = TailnetManager.shared.enabled
        status = TailnetManager.shared.status()
        try? await Task.sleep(for: .seconds(2))
      }
    }
  }
}

/// Built-in Tailscale node settings, sign-in, status, and sign-out.
struct TailscaleSettingsView: View {
  @Environment(\.openURL) private var openURL
  @State private var enabled = TailnetManager.shared.enabled
  @State private var status = TailnetManager.shared.status()
  @State private var busy = false
  @State private var error: String?
  @State private var autoOpenAuth = false
  @State private var lastOpenedAuthUrl: String?
  @State private var confirmSignOut = false
  @State private var copiedAddress = false

  private var state: ComputerState {
    TailscaleStatusSummary.state(enabled: enabled, status: status)
  }

  private var authURL: URL? {
    guard let raw = status.authUrl, !raw.isEmpty else { return nil }
    return URL(string: raw)
  }

  private var address: String? {
    if let dns = status.dnsName, !dns.isEmpty { return dns }
    return status.ips.first
  }

  var body: some View {
    List {
      Section {
        VStack(spacing: 10) {
          Image(systemName: "point.3.connected.trianglepath.dotted")
            .font(.system(size: 28, weight: .semibold))
            .foregroundStyle(status.isRunning ? AppTheme.onAccent : Color.primary)
            .frame(width: 60, height: 60)
            .background(
              status.isRunning ? AppTheme.accent : Color.primary.opacity(0.08),
              in: RoundedRectangle(cornerRadius: 16, style: .continuous)
            )
            .accessibilityHidden(true)

          Text("Tailscale")
            .font(.title2.weight(.semibold))

          HStack(spacing: 6) {
            ComputerStatusDot(state: state, size: 7)
            Text(TailscaleStatusSummary.badgeText(enabled: enabled, status: status))
              .font(.footnote.weight(.medium))
          }
          .padding(.horizontal, 10).padding(.vertical, 5)
          .background(Color.primary.opacity(0.06), in: Capsule())

          Text("Reach your computers from anywhere without installing the Tailscale app.")
            .font(.subheadline).foregroundStyle(.secondary)
            .multilineTextAlignment(.center)
            .padding(.top, 2)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
        .listRowBackground(Color.clear)
      }

      if !enabled {
        Section {
          Button {
            connect()
          } label: {
            Text(busy ? "Starting…" : "Sign in to Tailscale")
              .font(.body.weight(.semibold))
              .frame(maxWidth: .infinity).frame(height: 30)
          }
          .brandProminentButton()
          .controlSize(.large)
          .buttonBorderShape(.capsule)
          .disabled(busy)
        } footer: {
          Text("Runs inside Zuse so your device’s normal VPN slot stays free.")
            .frame(maxWidth: .infinity).multilineTextAlignment(.center)
        }
        .listRowBackground(Color.clear)
        .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
      } else if !status.isRunning {
        if status.needsLogin, let authURL {
          Section {
            Button {
              lastOpenedAuthUrl = authURL.absoluteString
              openURL(authURL)
            } label: {
              Label("Continue in browser", systemImage: "arrow.up.right")
                .font(.body.weight(.semibold))
                .frame(maxWidth: .infinity).frame(height: 30)
            }
            .brandProminentButton()
            .controlSize(.large)
            .buttonBorderShape(.capsule)
          } footer: {
            Text("Finish signing in to Tailscale in Safari, then return to Zuse.")
              .frame(maxWidth: .infinity).multilineTextAlignment(.center)
          }
          .listRowBackground(Color.clear)
          .listRowInsets(EdgeInsets(top: 4, leading: 0, bottom: 4, trailing: 0))
        } else if status.state == "needs_approval" {
          Section {
            Label(
              "Approve this device in your Tailscale admin console to finish connecting.",
              systemImage: "person.badge.clock"
            )
            .font(.subheadline)
            .foregroundStyle(.secondary)
          }
        } else {
          Section {
            HStack(spacing: 10) {
              ProgressView().controlSize(.small)
              Text(status.needsLogin ? "Preparing sign-in link…" : "Connecting to your tailnet…")
                .foregroundStyle(.secondary)
            }
          }
        }

        Section {
          Button {
            disconnect()
          } label: {
            SettingsRow(title: "Cancel", icon: "xmark")
          }
          .disabled(busy)
        }
      }

      if enabled
        && (address != nil || !(status.loginName ?? "").isEmpty
          || !(status.tailnetName ?? "").isEmpty)
      {
        Section("Connection") {
          if let address {
            Button {
              NativePlatform.copy(address)
              copiedAddress = true
            } label: {
              LabeledContent("Address") {
                HStack(spacing: 6) {
                  Text(address)
                    .font(.footnote.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                  Image(systemName: copiedAddress ? "checkmark" : "doc.on.doc")
                    .font(.caption)
                    .foregroundStyle(copiedAddress ? AppTheme.accent : .secondary)
                }
              }
            }
            .buttonStyle(.plain)
            .task(id: copiedAddress) {
              guard copiedAddress else { return }
              try? await Task.sleep(for: .seconds(1.5))
              copiedAddress = false
            }
          }
          if let ip = status.ips.first, ip != address {
            LabeledContent("Tailnet IP") {
              Text(ip)
                .font(.footnote.monospaced())
                .foregroundStyle(.secondary)
                .textSelection(.enabled)
            }
          }
          if let login = status.loginName, !login.isEmpty {
            LabeledContent("Account", value: login)
          }
          if let tailnet = status.tailnetName, !tailnet.isEmpty {
            LabeledContent("Tailnet", value: tailnet)
          }
        }
      }

      if let displayError = error ?? status.error, !displayError.isEmpty {
        Section {
          Label(displayError, systemImage: "exclamationmark.triangle")
            .font(.footnote)
            .foregroundStyle(.red)
            .textSelection(.enabled)
        }
      }

      if enabled && status.isRunning {
        Section {
          Button {
            disconnect()
          } label: {
            SettingsRow(title: "Disconnect", icon: "pause.circle")
          }
          .disabled(busy)
          Button(role: .destructive) {
            confirmSignOut = true
          } label: {
            SettingsRow(
              title: "Sign out of Tailscale",
              icon: "rectangle.portrait.and.arrow.right",
              destructive: true
            )
          }
          .disabled(busy)
        }
      }
    }
    .settingsList()
    .navigationTitle("Tailscale").compactNavigationTitle()
    .confirmationDialog(
      "Sign out of Tailscale?", isPresented: $confirmSignOut, titleVisibility: .visible
    ) {
      Button("Sign out", role: .destructive) { signOut() }
    } message: {
      Text("This removes this device’s built-in Tailscale keys. You can sign in again anytime.")
    }
    .task {
      while !Task.isCancelled {
        let next = TailnetManager.shared.status()
        status = next
        if next.isRunning || !enabled {
          autoOpenAuth = false
          lastOpenedAuthUrl = nil
        } else if autoOpenAuth,
          let raw = next.authUrl, !raw.isEmpty,
          lastOpenedAuthUrl != raw,
          let url = URL(string: raw)
        {
          lastOpenedAuthUrl = raw
          openURL(url)
        }
        try? await Task.sleep(for: .milliseconds(1500))
      }
    }
  }

  private func connect() {
    guard !busy else { return }
    enabled = true
    error = nil
    busy = true
    autoOpenAuth = true
    lastOpenedAuthUrl = nil
    let dir = FileManager.default.urls(
      for: .applicationSupportDirectory, in: .userDomainMask
    ).first?.appendingPathComponent("zuse-tailscale").path
    Task.detached(priority: .userInitiated) {
      if let dir { TailnetManager.shared.setStateDirectory(dir) }
      do {
        try TailnetManager.shared.start()
        let next = TailnetManager.shared.status()
        await MainActor.run {
          status = next
          busy = false
        }
      } catch {
        let next = TailnetManager.shared.status()
        await MainActor.run {
          self.error = error.localizedDescription
          enabled = false
          autoOpenAuth = false
          status = next
          busy = false
        }
      }
    }
  }

  private func disconnect() {
    guard !busy else { return }
    enabled = false
    error = nil
    busy = true
    autoOpenAuth = false
    lastOpenedAuthUrl = nil
    Task.detached(priority: .userInitiated) {
      TailnetManager.shared.stop()
      let next = TailnetManager.shared.status()
      await MainActor.run {
        status = next
        busy = false
      }
    }
  }

  private func signOut() {
    guard !busy else { return }
    busy = true
    error = nil
    autoOpenAuth = false
    lastOpenedAuthUrl = nil
    Task.detached(priority: .userInitiated) {
      do {
        try TailnetManager.shared.logout()
        let next = TailnetManager.shared.status()
        await MainActor.run {
          enabled = false
          status = next
          busy = false
        }
      } catch {
        let next = TailnetManager.shared.status()
        await MainActor.run {
          enabled = false
          self.error = error.localizedDescription
          status = next
          busy = false
        }
      }
    }
  }
}
