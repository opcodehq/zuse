import Foundation
import Testing

@testable import ZuseCore

@Suite struct TailnetConnectTests {
  @Test func publicOrMalformedAddressesAreRefused() {
    for input in [
      "", "example.com", "8.8.8.8", "100.128.0.1", "ftp://whizzy",
      "whizzy/path", "whizzy?x=1", "user@whizzy", "my mac", "my_mac", "-mac", "whizzy:0",
      "whizzy:70000", "100.101.102", "2001:db8::1",
      "https://example.com", "https://8.8.8.8", "https://", "https://user:pass@studio",
      "https://studio/path", "https://studio?x=1", "https://studio#fragment",
      "https://studio:0", "https://studio:70000", "https://my mac",
    ] {
      #expect(throws: ClientError.self, "\(input)") { try TailnetConnect.baseURL(input) }
    }
  }

}
