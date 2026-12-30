#!/bin/bash
# Protocol-independent correctness checks on Linux or macOS; Apple UI/crypto tests are separate.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
portable_dir="$root/.build/portable"
mkdir -p "$portable_dir/Sources/ZuseCore" "$portable_dir/Tests/ZuseCoreTests"
# Remove only our generated source links so removed tests cannot linger in a reused build directory.
for source in "$portable_dir"/Sources/ZuseCore/*.swift "$portable_dir"/Tests/ZuseCoreTests/*.swift; do
  [[ ! -L "$source" ]] || rm "$source"
done
for source in CloudGateway AccountTransport PairedTransport NativePairing CanonicalTranscript CanonicalWorkspace JSONValue ModelCatalog Transcript Diff MarkdownBlocks PairingLink ConnectionProfile ChatCreation WorkspaceCatalog SessionArchive InteractionResponse WorkspaceLocation CloudLifecycle AccountWorkspace CloudClient CloudContracts CloudLaunchFiles CloudChatChoices AgentLogins CloudTaskCommands CloudMessages SenderHeader MessageCodes MessageOutbox MessageQueue CloudHistory NewChatChoices CloudStartup RemoteAccess PairingHTTPDelegate RPCReply RPCClient LiveList Attachments AccountAuthorization SessionActivity ConnectionOwner ServeCommand ComputerAccess ServeConfiguration ToolPresentation TranscriptPresentation ComputerRoutes ComputerStatus RemoteSSH ChatList ChatListProjects ChatListPaging ChatPanes IssueBoard Interns Lead ZuseTrace TailnetConnect TailnetClient DictatedText Usage PullRequestMarkdown MessageBadges Visuals VisualCharts VisualSession AgentPages; do
  ln -sf "$root/Sources/ZuseCore/$source.swift" "$portable_dir/Sources/ZuseCore/$source.swift"
done
for source in CloudGatewayTests AccountTransportTests TranscriptTests MarkdownBlockTests ConnectionProfileTests ChatCreationTests NewChatChoicesTests CloudChatChoicesTests AgentLoginTests RPCTransportTests ProfileBindingTests LiveListTests ArchiveTests ConnectionTests ChatSessionTests CloudTaskCommandTests CloudMessageTests MessageOutboxTests MessageQueueTests CloudClientTests AccountWorkspaceTests CloudContractTests CloudStartupTests WorkspaceLocationTests AccountAuthorizationTests ConnectionOwnerTests ServeCommandTests RemoteSSHTests TailnetConnectTests TailnetTests DictatedTextTests UsageTests PullRequestMarkdownTests MessageBadgeTests VisualTests LeadTests; do
  ln -sf "$root/Tests/ZuseCoreTests/$source.swift" "$portable_dir/Tests/ZuseCoreTests/$source.swift"
done
for folder in Sources/ZuseShare Tests/ZuseShareTests Sources/ZuseWidgetLook Sources/ZuseProgress Tests/ZuseProgressTests Sources/ZuseAgentWidgets Tests/ZuseAgentWidgetsTests; do
  ln -sfn "$root/$folder" "$portable_dir/$folder"
done
cat > "$portable_dir/Package.swift" <<'MANIFEST'
// swift-tools-version: 6.0
import PackageDescription
#if os(Linux)
let packages: [Package.Dependency] = [.package(url: "https://github.com/apple/swift-crypto.git", exact: "4.0.0")]
let crypto: [Target.Dependency] = [.product(name: "Crypto", package: "swift-crypto")]
#else
let packages: [Package.Dependency] = []
let crypto: [Target.Dependency] = []
#endif
let package = Package(name: "ZusePortableChecks", platforms: [.macOS(.v15)], dependencies: packages, targets: [
  .target(name: "ZuseCore", dependencies: crypto),
  .testTarget(name: "ZuseCoreTests", dependencies: ["ZuseCore"]),
  .target(name: "ZuseShare"),
  .testTarget(name: "ZuseShareTests", dependencies: ["ZuseShare"]),
  .target(name: "ZuseWidgetLook"),
  .target(name: "ZuseProgress", dependencies: crypto + ["ZuseWidgetLook"]),
  .testTarget(name: "ZuseProgressTests", dependencies: ["ZuseProgress"]),
  .target(name: "ZuseAgentWidgets", dependencies: ["ZuseWidgetLook"]),
  .testTarget(name: "ZuseAgentWidgetsTests", dependencies: ["ZuseAgentWidgets"])
])
MANIFEST
export ZUSE_IOS_FIXTURES="$root/Tests/Fixtures"
# Timer and subprocess regressions need isolation from other suites on small CI runners.
swift test --no-parallel --jobs "${ZUSE_SWIFT_JOBS:-4}" --package-path "$portable_dir"
