import Foundation

/// A workspace the signed-in account works in. Cloud chats, repositories and agents belong to one;
/// the account's own computers don't (see docs/adr/0001).
public struct AccountWorkspace: Codable, Identifiable, Equatable, Sendable {
  /// How the server lists the space an account had before every account worked in a workspace.
  public static let personalID = "personal"
  public let id: String
  public let name: String?
  public let role: String?
  public init(id: String, name: String? = nil, role: String? = nil) {
    self.id = id
    self.name = name
    self.role = role
  }
  public static let personal = AccountWorkspace(id: personalID, role: "owner")
  public var isPersonal: Bool { id == Self.personalID }
  /// What cloud requests name; nil addresses the personal space.
  public var organizationID: String? { isPersonal ? nil : id }
  /// Billing members manage the plan but have no chats to open.
  public var canOpen: Bool { role != "billing" }
  /// The personal space has no name of its own, so it goes by the account's.
  public func title(accountName: String?) -> String {
    let name = name?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    if !name.isEmpty { return name }
    return isPersonal ? accountName ?? "Personal" : "Workspace"
  }
  public var subtitle: String {
    let role = (role ?? "member").capitalized
    return isPersonal ? "Personal · \(role)" : role
  }

  /// The workspace to work in: the one picked before while it can still be opened, else the
  /// personal space while it holds anything, else the first workspace.
  public static func choose(from listed: [AccountWorkspace], saved: String?) -> AccountWorkspace {
    let open = listed.filter(\.canOpen)
    return open.first { $0.id == saved } ?? open.first(where: \.isPersonal) ?? open.first
      ?? .personal
  }

  /// What is kept on this device for `workspace`, given the account's own identity, which ends
  /// in "personal".
  public static func identity(account: String, workspace: AccountWorkspace) -> String {
    guard let organization = workspace.organizationID,
      let end = account.range(of: "|", options: .backwards)
    else { return account }
    return account[..<end.upperBound] + organization
  }
}

/// How a cloud chat is shared in its workspace, as the signed-in member sees it.
public struct CloudChatSharing: Codable, Equatable, Sendable {
  public let yourPermission: String
  public let creatorDisplayName: String?
  public let canManage: Bool?
  public init(yourPermission: String, creatorDisplayName: String? = nil, canManage: Bool? = nil) {
    self.yourPermission = yourPermission
    self.creatorDisplayName = creatorDisplayName
    self.canManage = canManage
  }
}

extension CloudChat {
  public var isViewOnly: Bool { sharing.map { $0.yourPermission != "edit" } ?? false }
  /// Archiving a shared chat stays with whoever created it.
  public var canArchive: Bool { sharing?.canManage ?? true }
  /// Why the chat takes no messages, when it doesn't.
  public var viewOnlyNote: String? {
    guard isViewOnly else { return nil }
    let creator =
      sharing?.creatorDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    return "View only. \(creator.isEmpty ? "The creator" : creator) shared this chat with you."
  }
}

extension CloudClient {
  /// The account's workspaces, its personal space included while that holds anything.
  public func accountWorkspaces() async throws -> [AccountWorkspace] {
    guard
      case .array(let rows) = try await request("/v1/workspaces?includePersonal=true")[
        "workspaces"]
    else { throw ClientError("Couldn’t read your workspaces.") }
    return rows.compactMap { try? $0.decode(AccountWorkspace.self) }
  }
}
