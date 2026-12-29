// swift-tools-version: 6.0
import Foundation
import PackageDescription

var coreDependencies: [Target.Dependency] = []
var nativeTargets: [Target] = []
#if os(macOS)
  // Build with scripts/build-pairing-apple.py before resolving the package in Xcode.
  coreDependencies.append("ZusePairing")
  nativeTargets.append(.binaryTarget(name: "ZusePairing", path: "Native/ZusePairing.xcframework"))
  // Build with scripts/build-tailnet-apple.py to link Zuse's embedded Go tsnet node.
  let tailnetFramework = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()
    .appendingPathComponent("Native/ZuseTailnet.xcframework")
    .path
  if FileManager.default.fileExists(atPath: tailnetFramework) {
    coreDependencies.append("ZuseTailnet")
    nativeTargets.append(.binaryTarget(name: "ZuseTailnet", path: "Native/ZuseTailnet.xcframework"))
  }
#endif

let package = Package(
  name: "ZuseNative",
  platforms: [.iOS(.v18), .macOS(.v15)],
  products: [
    .library(name: "ZuseCore", targets: ["ZuseCore"]),
    // What the app and its share extension have in common, small enough for the extension.
    .library(name: "ZuseShare", targets: ["ZuseShare"]),
    // Running chats on the lock screen and in widgets, for the app and its widget extension.
    .library(name: "ZuseProgress", targets: ["ZuseProgress"]),
    // How widgets look, for the app and its widget extension.
    .library(name: "ZuseWidgetLook", targets: ["ZuseWidgetLook"]),
    // Widgets agents make, for the app and its widget extension.
    .library(name: "ZuseAgentWidgets", targets: ["ZuseAgentWidgets"]),
  ],
  targets: [
    .target(name: "ZuseCore", dependencies: coreDependencies),
    .testTarget(name: "ZuseCoreTests", dependencies: ["ZuseCore"]),
    .target(name: "ZuseShare"),
    .testTarget(name: "ZuseShareTests", dependencies: ["ZuseShare"]),
    .target(name: "ZuseWidgetLook"),
    .target(name: "ZuseProgress", dependencies: ["ZuseWidgetLook"]),
    .testTarget(name: "ZuseProgressTests", dependencies: ["ZuseProgress"]),
    .target(name: "ZuseAgentWidgets", dependencies: ["ZuseWidgetLook"]),
    .testTarget(name: "ZuseAgentWidgetsTests", dependencies: ["ZuseAgentWidgets"]),
  ] + nativeTargets
)
