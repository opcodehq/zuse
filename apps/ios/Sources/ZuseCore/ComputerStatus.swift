import Foundation

/// The one thing a computer row says about its connection.
public enum ComputerState: Sendable, Equatable {
  case connected
  case connecting
  case unreachable
  /// Saved but not the open connection.
  case idle
}

public enum ComputerStatusText {
  /// "Connected · Local network · 12 ms", "Connecting…",
  /// "Can’t reach · last connected 5 min ago".
  public static func line(
    _ state: ComputerState, route: String? = nil, rttMs: Int? = nil, lastConnected: Date? = nil,
    now: Date = Date()
  ) -> String {
    switch state {
    case .connected:
      let parts: [String?] = ["Connected", route, rttMs.map { "\($0) ms" }]
      return parts.compactMap { $0 }.joined(separator: " · ")
    case .connecting:
      return "Connecting…"
    case .unreachable:
      return lastConnected.map { "Can’t reach · last connected \(ago($0, now: now))" }
        ?? "Can’t reach"
    case .idle:
      return lastConnected.map { "Last connected \(ago($0, now: now))" } ?? "Not connected"
    }
  }

  public static func ago(_ date: Date, now: Date = Date()) -> String {
    let seconds = max(0, Int(now.timeIntervalSince(date)))
    switch seconds {
    case ..<60: return "just now"
    case ..<3600: return "\(seconds / 60) min ago"
    case ..<86400:
      let hours = seconds / 3600
      return hours == 1 ? "1 hour ago" : "\(hours) hours ago"
    default:
      let days = seconds / 86400
      return days == 1 ? "yesterday" : "\(days) days ago"
    }
  }

  /// What to do about an unreachable computer, from every route this device knows to it and
  /// whether this device's own Tailscale is on.
  public static func unreachableTip(
    routes: Set<RouteKind>, name: String, tailscale: Bool, usesSSH: Bool = false,
    onWiFi: Bool? = nil, onCellular: Bool? = nil
  ) -> String? {
    if usesSSH {
      return "Check that \(name) is on and that SSH (Remote Login) is allowed, then reconnect."
    }
    if routes.contains(.tailnet) {
      guard tailscale else {
        return routes.contains(.lan)
          ? "Turn on Tailscale on this device, or join the same Wi‑Fi as \(name)."
          : "Turn on Tailscale on this device to reach \(name)."
      }
      return routes.contains(.lan)
        ? "Tried its local network and Tailscale. Check that \(name) is awake with Zuse and Tailscale on."
        : "Check that \(name) is awake with Zuse and Tailscale on."
    }
    if routes.contains(.lan) || routes.contains(.loopback) {
      if onWiFi == false && onCellular == true {
        return
          "This device is on cellular data. Join the same Wi‑Fi as \(name) (or turn off mobile data briefly), or use Tailscale."
      }
      if onWiFi == true && onCellular == true {
        return
          "Join the same Wi‑Fi as \(name), try temporarily turning off cellular data or VPN, and allow Settings → Privacy & Security → Local Network → Zuse."
      }
      return
        "Join the same Wi‑Fi as \(name) (check VPN and Settings → Privacy & Security → Local Network → Zuse), or use Tailscale to reach it from anywhere."
    }
    return routes.isEmpty ? nil : "Check that \(name) is on and Zuse is running, then reconnect."
  }
}
