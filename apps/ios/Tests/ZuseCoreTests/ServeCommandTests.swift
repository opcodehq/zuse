#if os(macOS) || os(Linux)
  import Foundation
  import Testing
  #if os(macOS)
    import Darwin
  #else
    import Glibc
  #endif

  @testable import ZuseCore

  @Suite(.timeLimit(.minutes(1)))
  struct ServeCommandTests {
    @Test func argumentsRemainLiteralWithoutShellExpansion() async throws {
      let value = "$(printf unexpected); `printf unexpected` with spaces"
      let output = try await ServeCommand.run(
        executable: "/usr/bin/printf", arguments: ["%s", value])
      #expect(output == value)
    }

    @Test func failuresDoNotExposeSubprocessCredentials() async throws {
      do {
        _ = try await ServeCommand.run(
          executable: "/bin/sh", arguments: ["-c", "printf private-pairing-code >&2; exit 17"])
        Issue.record("Expected the command to fail")
      } catch let error as ClientError {
        #expect(!error.message.contains("private-pairing-code"))
      }
    }

  }
#endif
