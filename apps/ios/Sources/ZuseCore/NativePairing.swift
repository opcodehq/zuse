import Foundation

#if canImport(ZusePairing)
  import ZusePairing
#endif

#if canImport(Darwin)
  import Darwin
#elseif canImport(Glibc)
  import Glibc
#endif

/// Owns a loaded bridge for the lifetime of its function pointers. Rust serializes session state.
public final class NativePairing: @unchecked Sendable {
  private typealias Reply = UnsafeMutablePointer<CChar>
  private typealias Request = @convention(c) (UnsafePointer<UInt8>?, Int) -> Reply?
  private typealias Release = @convention(c) (Reply?) -> Void
  private let library: UnsafeMutableRawPointer?
  private let call: Request
  private let release: Release

  public init() throws {
    #if canImport(ZusePairing)
      // Direct references retain the static archive under Apple's dead stripping.
      library = nil
      call = zuse_mobile_request
      release = zuse_mobile_free
    #else
      let loaded: UnsafeMutableRawPointer?
      #if os(Linux)
        // Local integration tests supply the exact built library; Apple resolves linked symbols.
        if let path = ProcessInfo.processInfo.environment["ZUSE_NATIVE_PAIRING_LIBRARY"] {
          loaded = dlopen(path, RTLD_NOW | RTLD_LOCAL)
        } else {
          loaded = dlopen(nil, RTLD_NOW | RTLD_LOCAL)
        }
      #else
        loaded = dlopen(nil, RTLD_NOW | RTLD_LOCAL)
      #endif
      guard let loaded else { throw ClientError("Native pairing is unavailable in this build.") }
      guard let request = dlsym(loaded, "zuse_mobile_request"),
        let free = dlsym(loaded, "zuse_mobile_free")
      else {
        dlclose(loaded)
        throw ClientError("Native pairing is unavailable in this build.")
      }
      library = loaded
      call = unsafeBitCast(request, to: Request.self)
      release = unsafeBitCast(free, to: Release.self)
    #endif
  }
  deinit {
    if let library { dlclose(library) }
  }

  public func request(_ value: [String: JSONValue]) throws -> JSONValue {
    let bytes = try JSONEncoder().encode(JSONValue.object(value))
    guard bytes.count <= 24 * 1024 * 1024 else {
      throw ClientError("Pairing message exceeds the supported size.")
    }
    let result = bytes.withUnsafeBytes { raw in
      call(raw.bindMemory(to: UInt8.self).baseAddress, bytes.count)
    }
    guard let result else { throw ClientError("Native pairing is unavailable.") }
    defer { release(result) }
    let decoded = try JSONValue(json: Data(bytes: result, count: strlen(result)))
    guard decoded["error"].string == nil else {
      throw ClientError("Paired connection unavailable. Reconnect with a valid invitation.")
    }
    return decoded
  }
}

/// Lets a host confirm what this device already has of a chat, so it sends only the rest.
public enum TranscriptResume {
  /// The hint for `entries`, or nil when there is none to offer; the chat then loads afresh.
  public static func hint(for entries: [JSONValue]) async -> JSONValue? {
    await Task.detached(priority: .userInitiated) {
      guard let bridge = try? NativePairing(),
        let reply = try? bridge.request([
          "op": .string("transcriptResume"), "entries": .array(entries),
        ]), case .object = reply["resume"]
      else { return nil }
      return reply["resume"]
    }.value
  }
}
