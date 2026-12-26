import Foundation

/// Repository spellings as the desktop sidebar reads them (`crates/protocol` `repository_key`):
/// a remote URL in any form, or an identity like `github.com/owner/repo`.
public enum RepositorySpelling {
  /// The repository as lowercase `host/owner/repo`, from https, ssh or scp-style remotes, with or
  /// without `.git`. Nil for anything that isn't a repository location, such as the local-only
  /// identities `commit:<sha>` and `local:<hash>` an engine stamps on a checkout.
  public static func key(_ spelling: String) -> String? {
    // Case never distinguishes repositories: `HTTPS://…/Repo.GIT` is the same one.
    var text = Substring(spelling.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    var scheme = false
    for prefix in ["https://", "http://", "ssh://", "git://"] where text.hasPrefix(prefix) {
      text = text.dropFirst(prefix.count)
      scheme = true
      break
    }
    // `git@github.com:owner/repo` and `user@host/owner/repo`.
    if let at = text.firstIndex(of: "@"), !text[..<at].contains("/") {
      text = text[text.index(after: at)...]
    }
    // The authority ends at the first `/` of a URL, or at the `:` of the scp form
    // (`host:owner/repo`); a URL's `:port` is dropped.
    let authority: Substring
    var path: Substring
    let colon = text.firstIndex(of: ":")
    let slash = text.firstIndex(of: "/")
    if let colon, !scheme, slash.map({ colon < $0 }) ?? true {
      authority = text[..<colon]
      path = text[text.index(after: colon)...]
    } else if let slash {
      authority = text[..<slash]
      path = text[text.index(after: slash)...]
    } else {
      return nil
    }
    let host = authority.split(separator: ":", omittingEmptySubsequences: false).first ?? ""
    while path.hasSuffix("/") { path = path.dropLast() }
    if path.hasSuffix(".git") { path = path.dropLast(4) }
    let parts = path.split(separator: "/")
    guard parts.count >= 2, host.contains(".") else { return nil }
    return String(host) + "/" + parts.joined(separator: "/")
  }

  /// The repository a folder is a checkout of: its remote, with the in-repository path for a
  /// subfolder. Clones share the remote, while the engine's `repositoryId` changes form with a
  /// shallow clone, so the id only stands in without one.
  public static func project(id: String?, remote: String?) -> String? {
    guard let remote = remote.flatMap(key) else { return id }
    var base = Substring(id ?? "")
    for prefix in ["commit:", "local:"] where base.hasPrefix(prefix) {
      base = base.dropFirst(prefix.count)
      break
    }
    guard let colon = base.firstIndex(of: ":") else { return remote }
    return remote + base[colon...]
  }

  /// `owner/repo` for a repository spelling, in its own case. Nil when it isn't a repository.
  public static func ownerAndName(_ spelling: String) -> String? {
    guard key(spelling) != nil else { return nil }
    var text = Substring(spelling.trimmingCharacters(in: .whitespacesAndNewlines))
    while text.hasSuffix("/") { text = text.dropLast() }
    if text.lowercased().hasSuffix(".git") { text = text.dropLast(4) }
    let parts = text.split(whereSeparator: { $0 == "/" || $0 == ":" })
    guard parts.count >= 2 else { return nil }
    return parts[parts.count - 2] + "/" + parts[parts.count - 1]
  }

  /// The GitHub account that owns a repository, for its profile picture. Nil for other hosts
  /// and for names GitHub wouldn't accept as an account.
  public static func githubOwner(_ spelling: String) -> String? {
    guard let key = key(spelling), key.hasPrefix("github.com/"),
      let owner = ownerAndName(spelling)?.split(separator: "/").first.map(String.init),
      !owner.isEmpty, !owner.hasPrefix("."),
      owner.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || "-_.".contains($0)) })
    else { return nil }
    return owner
  }

  /// The owner's GitHub profile picture, as the desktop sidebar loads it.
  public static func avatarURL(_ spelling: String?) -> URL? {
    guard let owner = spelling.flatMap(githubOwner) else { return nil }
    return URL(string: "https://github.com/\(owner).png?size=80")
  }

  /// The last segment of a name like `acme/web`: what a project heading calls it.
  public static func shortName(_ name: String?) -> String? {
    guard let name = name?.trimmingCharacters(in: .whitespacesAndNewlines) else { return nil }
    var text = Substring(name)
    while text.hasSuffix("/") { text = text.dropLast() }
    let last = text.split(separator: "/").last.map(String.init) ?? ""
    return last.isEmpty ? nil : last
  }
}

/// One project as the Chats list names it: its short name and, when known, the repository it is
/// a checkout of.
public struct ProjectLabelInput: Hashable, Sendable {
  public let name: String
  public let repository: String?
  public init(name: String, repository: String?) {
    self.name = name
    self.repository = repository
  }
}

extension ChatList {
  /// Labels for a list of projects, as the desktop sidebar words them: each keeps its short name
  /// unless another project of a different repository has the same one (ignoring case); then
  /// every repository-backed project of that name reads `owner/repo` ("opcodehq/zuse" and
  /// "swarajbachu/zuse" instead of two "zuse").
  public static func projectLabels(_ projects: [ProjectLabelInput]) -> [String] {
    var repositories: [String: Set<String>] = [:]
    for project in projects {
      // A project without a repository counts as one more spelling, so it collides too.
      let key = project.repository.flatMap(RepositorySpelling.key) ?? ""
      repositories[project.name.lowercased(), default: []].insert(key)
    }
    return projects.map { project in
      guard (repositories[project.name.lowercased()]?.count ?? 0) > 1,
        let full = project.repository.flatMap(RepositorySpelling.ownerAndName)
      else { return project.name }
      return full
    }
  }
}

/// Where the Chats list puts each chat: one section per project, the computer's projects and
/// Zuse Cloud's merged by repository the way the desktop sidebar does.
struct ChatListPlacement {
  struct Section {
    let id: String
    let name: String?
    let repository: String?
    /// The computer project a new chat in this section starts in.
    let localProjectID: String?
  }
  private struct LocalGroup {
    let representative: ProjectRow
    var repository: String?
    var keys: Set<String>
  }
  private var localSections: [String: Section] = [:]
  private var cloudSections: [String: Section] = [:]

  init(projects: [ProjectRow], cloudChats: [CloudChat]) {
    // Clones and worktrees of one repository fold into one project; the first listed names it.
    // Folders outside a repository stand alone.
    var order: [String] = []
    var groups: [String: LocalGroup] = [:]
    var groupOfProject: [String: String] = [:]
    for project in projects where project.id != CanonicalWorkspace.projectless {
      let key =
        RepositorySpelling.project(id: project.repositoryId, remote: project.remoteRepository)
        .map { "repo:" + $0 } ?? "space:" + project.id
      groupOfProject[project.id] = key
      let spellings = [project.remoteRepository, project.repositoryId].compactMap { $0 }
      if groups[key] == nil {
        order.append(key)
        groups[key] = LocalGroup(representative: project, repository: nil, keys: [])
      }
      // The origin remote names the repository (and its owner's picture); an identity that is
      // itself a remote stands in.
      if groups[key]?.repository == nil {
        groups[key]?.repository = spellings.first { RepositorySpelling.key($0) != nil }
      }
      groups[key]?.keys.formUnion(spellings.compactMap(RepositorySpelling.key))
    }
    // A cloud chat joins the computer project checked out from its repository, never one that
    // merely shares a name; otherwise its repository gets a section of its own.
    var cloudOrder: [String] = []
    var cloudInputs: [String: ProjectLabelInput] = [:]
    var cloudGroupOf: [String: String] = [:]
    for chat in cloudChats {
      let wanted = chat.repositoryIdentity.flatMap(RepositorySpelling.key)
      // A subfolder project carries the same remote; the repository's root comes first.
      if let wanted,
        let match = order.first(where: { $0 == "repo:" + wanted })
          ?? order.first(where: { groups[$0]?.keys.contains(wanted) == true })
      {
        cloudGroupOf[chat.id] = match
        continue
      }
      let known = chat.repositoryName != CloudChat.unknownRepository
      let key = ChatList.cloudPlace + "|" + (wanted ?? chat.repositoryName.lowercased())
      cloudGroupOf[chat.id] = key
      if cloudInputs[key] == nil {
        cloudOrder.append(key)
        let name =
          (known ? RepositorySpelling.shortName(chat.repositoryName) : nil)
          ?? RepositorySpelling.shortName(chat.repositoryIdentity) ?? CloudChat.unknownRepository
        cloudInputs[key] = ProjectLabelInput(name: name, repository: chat.repositoryIdentity)
      }
    }
    let inputs =
      order.map { key in
        ProjectLabelInput(
          name: groups[key]!.representative.name, repository: groups[key]!.repository)
      } + cloudOrder.compactMap { cloudInputs[$0] }
    let labels = ChatList.projectLabels(inputs)
    var sectionOfGroup: [String: Section] = [:]
    for (index, key) in order.enumerated() {
      let group = groups[key]!
      sectionOfGroup[key] = Section(
        id: ChatList.computerPlace + "|" + group.representative.id, name: labels[index],
        repository: group.repository, localProjectID: group.representative.id)
    }
    for (index, key) in cloudOrder.enumerated() {
      sectionOfGroup[key] = Section(
        id: key, name: labels[order.count + index], repository: cloudInputs[key]?.repository,
        localProjectID: nil)
    }
    localSections = groupOfProject.compactMapValues { sectionOfGroup[$0] }
    cloudSections = cloudGroupOf.compactMapValues { sectionOfGroup[$0] }
  }

  /// The section for a chat in the computer project `projectID`.
  func section(project projectID: String) -> Section {
    if let section = localSections[projectID] { return section }
    // Chats without a project, and any whose project the computer no longer lists.
    return Section(
      id: ChatList.computerPlace + "|" + projectID, name: nil, repository: nil,
      localProjectID: projectID)
  }

  /// The section for a cloud chat.
  func section(cloud chat: CloudChat) -> Section {
    cloudSections[chat.id]
      ?? Section(
        id: ChatList.cloudPlace + "|" + chat.repositoryName.lowercased(),
        name: RepositorySpelling.shortName(chat.repositoryName), repository: nil,
        localProjectID: nil)
  }
}

extension CloudChat {
  /// The cloud computer is up: running, with its runtime not reported offline (the desktop's
  /// green cloud). A sleeping, starting or archived one is not.
  public var isOnline: Bool {
    state == "ready" && runtimeState != "offline"
  }
}
