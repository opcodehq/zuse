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
for source in CloudGateway AccountTransport PairedTransport NativePairing CanonicalTranscript CanonicalWorkspace JSONValue ModelCatalog Transcript Diff MarkdownBlocks PairingLink ConnectionProfile ChatCreation WorkspaceCatalog SessionArchive InteractionResponse WorkspaceLocation CloudLifecycle CloudClient CloudContracts RemoteAccess PairingHTTPDelegate RPCReply RPCClient LiveList Attachments AccountAuthorization SessionActivity ConnectionOwner ServeCommand ComputerAccess ServeConfiguration ToolPresentation TranscriptPresentation ComputerRoutes ComputerStatus RemoteSSH ChatList ChatListProjects ChatListPaging ChatPanes IssueBoard Zappers ZuseTrace TailnetConnect; do
  ln -sf "$root/Sources/ZuseCore/$source.swift" "$portable_dir/Sources/ZuseCore/$source.swift"
done
for source in CloudGatewayTests AccountTransportTests TranscriptTests MarkdownBlocksTests FilePreviewsTests ChatPanesTests ConnectionProfileTests ChatCreationTests RPCReplyTests RPCTransportTests LiveListTests WorkspaceCatalogTests ArchiveTests ConnectionTests CloudClientTests CloudContractTests WorkspaceLocationTests AccountAuthorizationTests SessionActivityTests ConnectionOwnerTests ServeCommandTests ComputerAccessTests ServeConfigurationTests ToolPresentationTests TranscriptPresentationTests RemoteSSHTests ChatListTests TailnetConnectTests; do
  ln -sf "$root/Tests/ZuseCoreTests/$source.swift" "$portable_dir/Tests/ZuseCoreTests/$source.swift"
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
  .testTarget(name: "ZuseCoreTests", dependencies: ["ZuseCore"])
])
MANIFEST
# Timer and subprocess regressions need isolation from other suites on small CI runners.
swift test --no-parallel --jobs "${ZUSE_SWIFT_JOBS:-4}" --package-path "$portable_dir"
