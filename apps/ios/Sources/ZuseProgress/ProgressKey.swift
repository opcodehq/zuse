import Foundation

#if canImport(CryptoKit)
  import CryptoKit
#else
  import Crypto
#endif

/// Opens the titles your computers close for this phone. Zuse's server passes them on without
/// being able to read them.
public struct ProgressKey: Sendable {
  let key: SymmetricKey

  public init() { key = SymmetricKey(size: .bits256) }
  init?(encoded: String) {
    guard let data = Data(base64Encoded: encoded), data.count == 32 else { return nil }
    key = SymmetricKey(data: data)
  }
  /// As a computer takes it.
  public var encoded: String { data.base64EncodedString() }
  private var data: Data { key.withUnsafeBytes { Data($0) } }

  public func title(of chat: ProgressChat) -> String? {
    guard let sealed = chat.sealed.flatMap({ Data(base64Encoded: $0) }),
      let box = try? AES.GCM.SealedBox(combined: sealed),
      let title = try? AES.GCM.open(box, using: key, authenticating: Data(chat.id.utf8))
    else { return nil }
    return String(data: title, encoding: .utf8)
  }
}

#if os(iOS)
  import Security

  /// The key lives in the app group's part of the keychain, where the widgets reach it too.
  extension ProgressKey {
    public static func saved() -> ProgressKey? {
      var query = item
      query[kSecReturnData as String] = true
      var value: CFTypeRef?
      guard SecItemCopyMatching(query as CFDictionary, &value) == errSecSuccess,
        let data = value as? Data
      else { return nil }
      return ProgressKey(encoded: data.base64EncodedString())
    }
    /// The saved key, made now if there is none.
    public static func current() -> ProgressKey? {
      if let saved = saved() { return saved }
      let key = ProgressKey()
      var entry = item
      entry[kSecValueData as String] = key.data
      entry[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
      return SecItemAdd(entry as CFDictionary, nil) == errSecSuccess ? key : nil
    }
    public static func erase() { SecItemDelete(item as CFDictionary) }

    private static var item: [String: Any] {
      [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: "sh.zuse.native",
        kSecAttrAccount as String: "progress",
        kSecAttrAccessGroup as String: ProgressStore.appGroup,
      ]
    }
  }
#endif
