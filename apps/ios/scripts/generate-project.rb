# Regenerates Zuse.xcodeproj, App/Info.plist, App/MacInfo.plist and the extensions' Info.plist.
# Requires Ruby with the xcodeproj gem; run from any directory:
#   ruby apps/ios/scripts/generate-project.rb
# Object identifiers are derived from the project structure, so rerunning
# without source changes leaves the project file untouched.
require 'xcodeproj'
require 'json'
require 'fileutils'

ROOT = File.expand_path('..', __dir__)
PROJECT_PATH = File.join(ROOT, 'Zuse.xcodeproj')
PROFILE = JSON.parse(File.read(File.join(ROOT, 'config/deployment-profiles.json'))).fetch('production')
SWIFT_VERSION = '6.0'
MARKETING_VERSION = '2.2.2'
# The App Store team; the iOS app ships as the existing Zuse app (com.zuse.sh).
TEAM = 'HMCST4VV42'
# Bundled as-is; see README.md for where each resource comes from.
RESOURCES = %w[
  UIParser.js Assets.xcassets
  Diagram.html Mermaid.js Mermaid-LICENSE.txt ThirdPartyNotices.txt PrivacyInfo.xcprivacy
  ../../../crates/markdown/src/visualization.css ../../../crates/markdown/src/visualization-charts.js
].freeze

project = Xcodeproj::Project.new(PROJECT_PATH)
app_group = project.main_group.new_group('App', 'App')
sources = Dir.glob(File.join(ROOT, 'App/*.swift')).sort.map { |path| app_group.new_file(File.basename(path)) }
resources = RESOURCES.map { |name| app_group.new_file(name) }

# ZuseCore is the local Swift package; Textual renders Markdown and Citadel
# provides SSH sign-in and port forwarding for computers added over SSH.
core = project.new(Xcodeproj::Project::Object::XCLocalSwiftPackageReference)
core.relative_path = '.'
textual = project.new(Xcodeproj::Project::Object::XCRemoteSwiftPackageReference)
textual.repositoryURL = 'https://github.com/gonzalezreal/textual.git'
textual.requirement = { 'kind' => 'exactVersion', 'version' => '0.5.0' }
citadel = project.new(Xcodeproj::Project::Object::XCRemoteSwiftPackageReference)
citadel.repositoryURL = 'https://github.com/orlandos-nl/Citadel.git'
citadel.requirement = { 'kind' => 'upToNextMinorVersion', 'minimumVersion' => '0.12.1' }
project.root_object.package_references.push(core, textual, citadel)
# The share extension links only what it needs: the system ends extensions that use much memory.
SHARE = [['ZuseShare', core]].freeze
WIDGETS = [['ZuseProgress', core], ['ZuseAgentWidgets', core], ['ZuseWidgetLook', core]].freeze
PACKAGE_PRODUCTS = ([['ZuseCore', core], ['Textual', textual], ['Citadel', citadel]] + SHARE + WIDGETS).freeze

def link_packages(project, target, products)
  products.each do |name, package|
    product = project.new(Xcodeproj::Project::Object::XCSwiftPackageProductDependency)
    product.product_name = name
    product.package = package
    target.package_product_dependencies << product
    build = project.new(Xcodeproj::Project::Object::PBXBuildFile)
    build.product_ref = product
    target.frameworks_build_phase.files << build
  end
end

def configure(target, settings)
  target.build_configurations.each { |config| config.build_settings.merge!(settings) }
end

def app_target(project, name, platform, deployment, sources, resources, settings)
  target = project.new_target(:application, name, platform, deployment)
  target.product_name = 'Zuse Native'
  target.product_reference.path = 'Zuse Native.app'
  sources.each { |file| target.source_build_phase.add_file_reference(file) }
  resources.each { |file| target.resources_build_phase.add_file_reference(file) }
  link_packages(project, target, PACKAGE_PRODUCTS)
  configure(target, {
    'PRODUCT_NAME' => 'Zuse Native',
    'SWIFT_VERSION' => SWIFT_VERSION,
    'GENERATE_INFOPLIST_FILE' => 'NO',
    'CODE_SIGN_STYLE' => 'Automatic',
    'DEVELOPMENT_TEAM' => TEAM,
    # Release builds pass CURRENT_PROJECT_VERSION on the xcodebuild command line.
    'CURRENT_PROJECT_VERSION' => '1',
    'MARKETING_VERSION' => MARKETING_VERSION
  }.merge(settings))
  target
end

def ui_test_target(project, name, platform, deployment, app, directory, settings)
  target = project.new_target(:ui_test_bundle, name, platform, deployment)
  target.add_dependency(app)
  group = project.main_group.new_group(directory, directory)
  Dir.glob(File.join(ROOT, directory, '*.swift')).sort.each do |path|
    target.source_build_phase.add_file_reference(group.new_file(File.basename(path)))
  end
  configure(target, {
    'SWIFT_VERSION' => SWIFT_VERSION,
    'GENERATE_INFOPLIST_FILE' => 'YES',
    'DEVELOPMENT_TEAM' => TEAM,
    'TEST_TARGET_NAME' => app.name
  }.merge(settings))
  target
end

# The Mac app shares the protocol, persistence and SwiftUI presentation with iOS.
# Keep platform integration behind NativePlatform rather than forking app behavior.
ios = app_target(project, 'Zuse', :ios, '18.0', sources, resources, {
  'PRODUCT_BUNDLE_IDENTIFIER' => 'com.zuse.sh',
  'INFOPLIST_FILE' => 'App/Info.plist',
  'CODE_SIGN_ENTITLEMENTS' => 'App/Zuse.entitlements',
  'ASSETCATALOG_COMPILER_APPICON_NAME' => 'AppIcon',
  'TARGETED_DEVICE_FAMILY' => '1,2',
  'SUPPORTS_MACCATALYST' => 'NO',
  'SUPPORTS_MAC_DESIGNED_FOR_IPHONE_IPAD' => 'NO'
})
mac = app_target(project, 'ZuseMac', :osx, '15.0', sources, resources, {
  'PRODUCT_BUNDLE_IDENTIFIER' => 'sh.zuse.native.mac',
  'INFOPLIST_FILE' => 'App/MacInfo.plist',
  'ASSETCATALOG_COMPILER_APPICON_NAME' => 'MacAppIcon',
  'ENABLE_HARDENED_RUNTIME' => 'YES',
  'COMBINE_HIDPI_IMAGES' => 'YES'
})
# An extension inside the iPhone app, with the sources in its own folder.
def extension_target(project, app, name, folder, identifier, products, resources)
  target = project.new_target(:app_extension, name, :ios, '18.0')
  group = project.main_group.new_group(folder, folder)
  Dir.glob(File.join(ROOT, folder, '*.swift')).sort.each do |path|
    target.source_build_phase.add_file_reference(group.new_file(File.basename(path)))
  end
  resources.each { |file| target.resources_build_phase.add_file_reference(file) }
  link_packages(project, target, products)
  configure(target, {
    'PRODUCT_BUNDLE_IDENTIFIER' => identifier,
    'PRODUCT_NAME' => '$(TARGET_NAME)',
    'INFOPLIST_FILE' => "#{folder}/Info.plist",
    'CODE_SIGN_ENTITLEMENTS' => 'App/Extensions.entitlements',
    'GENERATE_INFOPLIST_FILE' => 'NO',
    'SWIFT_VERSION' => SWIFT_VERSION,
    'CODE_SIGN_STYLE' => 'Automatic',
    'DEVELOPMENT_TEAM' => TEAM,
    'CURRENT_PROJECT_VERSION' => '1',
    'MARKETING_VERSION' => MARKETING_VERSION,
    'TARGETED_DEVICE_FAMILY' => '1,2',
    'SKIP_INSTALL' => 'YES',
    'APPLICATION_EXTENSION_API_ONLY' => 'YES'
  })
  app.add_dependency(target)
  target
end
privacy = resources.find { |file| file.path == 'PrivacyInfo.xcprivacy' }
assets = resources.find { |file| file.path == 'Assets.xcassets' }
extensions = [
  # Zuse on the iPhone and iPad share sheet. It keeps what is shared in the app group and opens the app.
  extension_target(project, ios, 'ZuseShareExtension', 'ShareExtension', 'com.zuse.sh.share', SHARE, [privacy]),
  # The Live Activity and the widgets.
  extension_target(project, ios, 'ZuseWidgetExtension', 'WidgetExtension', 'com.zuse.sh.widgets', WIDGETS, [privacy, assets])
]
embed = ios.new_copy_files_build_phase('Embed Foundation Extensions')
embed.symbol_dst_subfolder_spec = :plug_ins
extensions.each do |target|
  embed.add_file_reference(target.product_reference).settings = { 'ATTRIBUTES' => ['RemoveHeadersOnCopy'] }
end
# Both apps build "Zuse Native.app"; a distinct display name keeps their
# product references from hashing to the same identifier.
mac.product_reference.name = 'Zuse Native (Mac).app'
ios_tests = ui_test_target(project, 'ZuseUITests', :ios, '18.0', ios, 'UITests', {
  'PRODUCT_BUNDLE_IDENTIFIER' => 'com.zuse.sh.uitests',
  'TARGETED_DEVICE_FAMILY' => '1,2'
})
mac_tests = ui_test_target(project, 'ZuseMacUITests', :osx, '15.0', mac, 'MacUITests', {
  'PRODUCT_BUNDLE_IDENTIFIER' => 'sh.zuse.native.mac.uitests'
})

# Tests of the model itself, inside the Mac app.
model_tests = project.new_target(:unit_test_bundle, 'ZuseMacModelTests', :osx, '15.0')
model_tests.add_dependency(mac)
model_group = project.main_group.new_group('ModelTests', 'ModelTests')
Dir.glob(File.join(ROOT, 'ModelTests', '*.swift')).sort.each do |path|
  model_tests.source_build_phase.add_file_reference(model_group.new_file(File.basename(path)))
end
core_product = project.new(Xcodeproj::Project::Object::XCSwiftPackageProductDependency)
core_product.product_name = 'ZuseCore'
core_product.package = core
model_tests.package_product_dependencies << core_product
configure(model_tests, {
  'PRODUCT_BUNDLE_IDENTIFIER' => 'sh.zuse.native.mac.modeltests',
  'SWIFT_VERSION' => SWIFT_VERSION,
  'GENERATE_INFOPLIST_FILE' => 'YES',
  'DEVELOPMENT_TEAM' => TEAM,
  'TEST_HOST' => '$(BUILT_PRODUCTS_DIR)/Zuse Native.app/Contents/MacOS/Zuse Native',
  'BUNDLE_LOADER' => '$(TEST_HOST)'
})

# new_target links Foundation/Cocoa through SDK-versioned paths. Swift links
# system frameworks automatically, so drop them to keep the project SDK-neutral.
project.frameworks_group.recursive_children.grep(Xcodeproj::Project::Object::PBXFileReference).each(&:remove_from_project)
project.frameworks_group.remove_from_project

# Twice: target dependency proxies embed target identifiers as plain strings,
# so the second pass hashes them after the targets themselves are stable.
2.times { project.predictabilize_uuids }
project.save
[[ios, [ios_tests]], [mac, [mac_tests, model_tests]]].each do |app, tests|
  scheme = Xcodeproj::XCScheme.new
  scheme.add_build_target(app)
  scheme.set_launch_target(app)
  tests.each { |target| scheme.add_test_target(target) }
  scheme.save_as(PROJECT_PATH, app.name, true)
end

ios_info = {
  'CFBundleDisplayName' => 'Zuse',
  'CFBundleIdentifier' => '$(PRODUCT_BUNDLE_IDENTIFIER)',
  'CFBundleExecutable' => '$(EXECUTABLE_NAME)',
  'CFBundleName' => '$(PRODUCT_NAME)',
  'CFBundlePackageType' => 'APPL',
  'CFBundleShortVersionString' => '$(MARKETING_VERSION)',
  'CFBundleVersion' => '$(CURRENT_PROJECT_VERSION)',
  'LSRequiresIPhoneOS' => true,
  'UILaunchScreen' => {},
  # Animations run at the screen's full rate, 120 Hz on iPhone Pro, instead of 60.
  'CADisableMinimumFrameDurationOnPhone' => true,
  'NSCameraUsageDescription' => 'Take photos to add to a chat, and scan a pairing QR code to connect to your computer.',
  'NSLocalNetworkUsageDescription' => 'Connect to your Zuse computer on the local network.',
  'NSMicrophoneUsageDescription' => 'Dictate messages instead of typing them. What you say is turned into text on your device.',
  'NSSpeechRecognitionUsageDescription' => 'Turn what you say into text for your message, on your device.',
  # A tailnet address (*.ts.net) carries only end-to-end encrypted pairing records, so plain
  # HTTP to it is allowed, as on the local network.
  'NSAppTransportSecurity' => {
    'NSAllowsLocalNetworking' => true,
    'NSExceptionDomains' => {
      # Tailscale's address range counts as public to iOS. Pairing over them is encrypted by WireGuard.
      '100.64.0.0/10' => { 'NSExceptionAllowsInsecureHTTPLoads' => true },
      'ts.net' => { 'NSIncludesSubdomains' => true, 'NSExceptionAllowsInsecureHTTPLoads' => true }
    }
  },
  'NSSupportsLiveActivities' => true,
  # Running chats change more often than iOS lets an activity by default.
  'NSSupportsLiveActivitiesFrequentUpdates' => true,
  # The server's silent pushes keep the widgets current.
  'UIBackgroundModes' => ['remote-notification'],
  # zuse://pair?link=… opens an invitation shared from a computer.
  'CFBundleURLTypes' => [{ 'CFBundleURLName' => 'sh.zuse.native.pairing', 'CFBundleURLSchemes' => ['zuse'] }],
  'UIApplicationSceneManifest' => { 'UIApplicationSupportsMultipleScenes' => false },
  'UISupportedInterfaceOrientations' => %w[
    UIInterfaceOrientationPortrait UIInterfaceOrientationLandscapeLeft UIInterfaceOrientationLandscapeRight
  ],
  'UISupportedInterfaceOrientations~ipad' => %w[
    UIInterfaceOrientationPortrait UIInterfaceOrientationPortraitUpsideDown
    UIInterfaceOrientationLandscapeLeft UIInterfaceOrientationLandscapeRight
  ],
  'WorkOSClientID' => PROFILE.fetch('workosPublicClientId'),
  'ZuseAPIURL' => PROFILE.fetch('apiUrl'),
  # Export compliance: false tells Apple no encryption documents are needed, so builds skip the
  # question. That holds only while the app is not sold in France. Before turning France on, set
  # this to true and add the ITSEncryptionExportComplianceCode Apple issues for the approved
  # documentation (ANSSI dossier 35826716). True without that code makes Apple reject the upload.
  'ITSAppUsesNonExemptEncryption' => false
}
Xcodeproj::Plist.write_to_path(ios_info, File.join(ROOT, 'App/Info.plist'))
shared = { 'com.apple.security.application-groups' => ['group.com.zuse.sh'] }
# An archive for the App Store is signed for the production service instead.
Xcodeproj::Plist.write_to_path(shared.merge('aps-environment' => 'development'), File.join(ROOT, 'App/Zuse.entitlements'))
Xcodeproj::Plist.write_to_path(shared, File.join(ROOT, 'App/Extensions.entitlements'))
extension_info = ios_info.slice(
  'CFBundleDisplayName', 'CFBundleIdentifier', 'CFBundleExecutable', 'CFBundleName',
  'CFBundleShortVersionString', 'CFBundleVersion'
).merge('CFBundlePackageType' => 'XPC!')
share_info = extension_info.merge(
  'NSExtension' => {
    'NSExtensionPointIdentifier' => 'com.apple.share-services',
    'NSExtensionPrincipalClass' => 'ShareViewController',
    'NSExtensionAttributes' => {
      'NSExtensionActivationRule' => {
        'NSExtensionActivationSupportsText' => true,
        'NSExtensionActivationSupportsWebURLWithMaxCount' => 10,
        'NSExtensionActivationSupportsImageWithMaxCount' => 50,
        'NSExtensionActivationSupportsMovieWithMaxCount' => 50,
        'NSExtensionActivationSupportsFileWithMaxCount' => 50
      }
    }
  }
)
Xcodeproj::Plist.write_to_path(share_info, File.join(ROOT, 'ShareExtension/Info.plist'))
Xcodeproj::Plist.write_to_path(
  extension_info.merge('NSExtension' => { 'NSExtensionPointIdentifier' => 'com.apple.widgetkit-extension' }),
  File.join(ROOT, 'WidgetExtension/Info.plist')
)
mac_info = ios_info.reject { |key, _| key.start_with?('UI', 'NSSupportsLive') || %w[LSRequiresIPhoneOS CADisableMinimumFrameDurationOnPhone].include?(key) }
mac_info['NSPrincipalClass'] = 'NSApplication'
mac_info['LSMinimumSystemVersion'] = '$(MACOSX_DEPLOYMENT_TARGET)'
Xcodeproj::Plist.write_to_path(mac_info, File.join(ROOT, 'App/MacInfo.plist'))
puts "Generated #{PROJECT_PATH}"
