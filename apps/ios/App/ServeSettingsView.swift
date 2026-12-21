import SwiftUI
import ZuseCore

/// macOS: share this Mac with `zuse serve` and pair it directly.
/// iOS: the commands to run on a desktop or server.
struct ServeSettingsView: View {
  let workspace: WorkspaceModel
  @State private var lan = true
  @State private var tailscaleServe = false
  @State private var busy = false
  @State private var status: String?
  @State private var notice: String?
  @State private var failure: String?
  @AppStorage("native.serveExecutable") private var executable = "zuse"

  var body: some View {
    #if os(macOS)
      Form {
        Section {
          Text(
            "Keep Zuse running on this Mac so your phone and other devices can connect to it."
          )
          .font(.callout).foregroundStyle(.secondary)
          Toggle("Allow devices on this network", isOn: $lan).tint(AppTheme.accent)
          Toggle("Also share over Tailscale HTTPS", isOn: $tailscaleServe)
            .tint(AppTheme.accent).disabled(!lan)
          LabeledContent("Command") {
            Text(ShareComputer.serveCommand(lan: lan, tailscaleServe: tailscaleServe))
              .font(.system(.callout, design: .monospaced)).textSelection(.enabled)
          }
          HStack {
            Button("Stop sharing", role: .destructive) {
              Task { await run(ShareComputer.removeServiceArguments, done: "Sharing stopped.") }
            }
            Spacer()
            Button("Keep running") {
              Task {
                await run(
                  ShareComputer.serviceArguments(lan: lan, tailscaleServe: tailscaleServe),
                  done: "Zuse will keep running, including after a restart.")
              }
            }.buttonStyle(.borderedProminent)
          }
          Button("Pair this Mac", systemImage: "laptopcomputer") {
            Task { await pairThisMac() }
          }
        } header: {
          Text("Share this Mac")
        } footer: {
          Text("Runs `zuse daemon install --serve` with the options above.")
        }
        Section("Status") {
          if let status {
            Text(status).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
          } else {
            Text("No status yet.").font(.caption).foregroundStyle(.secondary)
          }
          Button("Refresh", systemImage: "arrow.clockwise") { Task { await refresh() } }
        }
        Section("Zuse command line") {
          TextField("Executable", text: $executable).verbatimInput()
        }
        if let notice { Text(notice).font(.footnote).foregroundStyle(.secondary) }
        if let failure { Text(failure).font(.footnote).foregroundStyle(.red) }
      }
      .settingsList()
      .navigationTitle("Share this Mac")
      .disabled(busy)
      .overlay { if busy { ProgressView() } }
      .task { await refresh() }
    #else
      List {
        Section("Desktop") {
          SettingsRow(
            title: "Zuse on Mac, Windows, or Linux",
            subtitle: "Open Zuse and choose Settings → Devices → Connect a device.",
            icon: "desktopcomputer",
            subtitleLines: nil
          )
        }
        Section {
          SetupCommandStep(
            caption: "Accept connections on your network",
            command: ShareComputer.serveCommand(lan: true)
          )
          SetupCommandStep(
            caption: "Print a pairing link to scan or paste",
            command: ShareComputer.pairCommand
          )
          SetupCommandStep(
            caption: "Keep running after a restart",
            command: "zuse " + ShareComputer.serviceArguments(lan: true).joined(separator: " ")
          )
        } header: {
          Text("Headless or server")
        } footer: {
          Text("Or skip the commands: Add computer → Connect with SSH sets it up for you.")
        }
        Section {
          SetupCommandStep(
            caption: "Link to your Zuse account",
            command: ShareComputer.linkCommand
          )
          NavigationLink {
            TailscaleSettingsView()
          } label: {
            HStack(spacing: 12) {
              SettingsIcon(symbol: "point.3.connected.trianglepath.dotted")
              VStack(alignment: .leading, spacing: 1) {
                Text("Built-in Tailscale").foregroundStyle(.primary)
                Text("Reach your tailnet directly from Zuse")
                  .font(.footnote).foregroundStyle(.secondary).lineLimit(1)
              }
              Spacer(minLength: 8)
              TailscaleStatusBadge()
            }
            .contentShape(Rectangle())
          }
        } header: {
          Text("Reach it from anywhere")
        }
      }
      .settingsList()
      .navigationTitle("Set up a computer").compactNavigationTitle()
    #endif
  }

  #if os(macOS)
    private func refresh() async {
      do {
        status = try await ServeCommand.run(
          executable: executable, arguments: ShareComputer.statusArguments, timeout: .seconds(20)
        ).trimmingCharacters(in: .whitespacesAndNewlines)
      } catch {
        status = nil
        failure = error.localizedDescription
      }
    }

    private func run(_ arguments: [String], done: String) async {
      guard !busy else { return }
      busy = true
      failure = nil
      notice = nil
      defer { busy = false }
      do {
        // Output can include invitations; show only a fixed confirmation.
        _ = try await ServeCommand.run(executable: executable, arguments: arguments)
        notice = done
      } catch {
        failure = error.localizedDescription
      }
      await refresh()
    }

    private func pairThisMac() async {
      guard !busy else { return }
      busy = true
      failure = nil
      notice = nil
      defer { busy = false }
      do {
        let output = try await ServeCommand.run(
          executable: executable,
          arguments: ShareComputer.pairArguments(label: NativePlatform.deviceName),
          timeout: .seconds(30))
        guard let link = try PairJSON(output: output).invitation else {
          throw ClientError("Zuse did not return a link. Start sharing first, then try again.")
        }
        // A loopback link is fine here: it points at this Mac.
        try await workspace.pair(link, allowLoopback: true)
        notice = "This Mac is connected."
      } catch {
        failure =
          (error as? ClientError)?.message
          ?? "Couldn’t pair this Mac. Start sharing first, then try again."
      }
    }
  #endif
}

/// A caption paired cleanly with a copyable shell command, without a divider between them.
private struct SetupCommandStep: View {
  let caption: String
  let command: String

  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      Text(caption)
        .font(.footnote)
        .foregroundStyle(.secondary)
      CopyableCommand(command: command)
    }
    .padding(.vertical, 4)
  }
}
