import Foundation

/// What new chats were last started with, so the next one starts the same way whichever computer
/// it runs on. Everything is checked against what that computer offers before it is used.
public struct NewChatChoices: Codable, Equatable, Sendable {
  /// The place name cloud chats remember their repository under; computers use their own id.
  public static let cloudPlace = "cloud"

  /// Whether the last chat was started on a cloud computer.
  public var cloud = false
  /// The engine's access level (`AccessLevel`), or nil when it was never changed.
  public var access: String?
  /// Whether chats on a computer start in a worktree of their own.
  public var freshWorktree = false
  /// The cloud computer size.
  public var size: String?
  public private(set) var agent: String?
  private var models: [String: String] = [:]
  private var options: [String: [String: String]] = [:]
  private var projects: [String: String] = [:]
  /// The last repository, as `RepositorySpelling.key`: the same one is picked on any computer.
  private var repository: String?
  /// Starred models as `agent/model`, in the order they were starred.
  private var starred: [String] = []
  /// The account last picked for each agent, by where its accounts are: `place/agent`.
  private var accounts: [String: String] = [:]

  public init() {}

  private enum CodingKeys: String, CodingKey {
    case cloud, access, freshWorktree, size, agent, models, options, projects, repository
    case starred, accounts
  }
  /// Missing fields keep their defaults, so a later version's choices still load.
  public init(from decoder: Decoder) throws {
    let c = try decoder.container(keyedBy: CodingKeys.self)
    cloud = try c.decodeIfPresent(Bool.self, forKey: .cloud) ?? false
    access = try c.decodeIfPresent(String.self, forKey: .access)
    freshWorktree = try c.decodeIfPresent(Bool.self, forKey: .freshWorktree) ?? false
    size = try c.decodeIfPresent(String.self, forKey: .size)
    agent = try c.decodeIfPresent(String.self, forKey: .agent)
    models = try c.decodeIfPresent([String: String].self, forKey: .models) ?? [:]
    options = try c.decodeIfPresent([String: [String: String]].self, forKey: .options) ?? [:]
    projects = try c.decodeIfPresent([String: String].self, forKey: .projects) ?? [:]
    repository = try c.decodeIfPresent(String.self, forKey: .repository)
    starred = try c.decodeIfPresent([String].self, forKey: .starred) ?? []
    accounts = try c.decodeIfPresent([String: String].self, forKey: .accounts) ?? [:]
  }

  // MARK: Model

  /// The model last used, for a label before a computer's catalog has loaded.
  public var model: String? { agent.flatMap { models[$0] } }

  public mutating func pick(agent: String, model: String) {
    self.agent = agent
    models[agent] = model
  }
  public mutating func pick(options: [String: String], agent: String, model: String) {
    self.options[agent + "/" + model] = options
  }
  /// The agent to start with: the last one while `usable`, else the first usable, else the first.
  public func agent(in catalog: [ModelProvider], usable: (String) -> Bool = { _ in true })
    -> ModelProvider?
  {
    let usableAgents = catalog.filter { usable($0.id) }
    return usableAgents.first { $0.id == agent } ?? usableAgents.first ?? catalog.first
  }
  /// The model last used with this agent while it is still offered, else its default.
  public func model(in provider: ModelProvider) -> String {
    let last = models[provider.id]
    return provider.models.first { $0.id == last }?.id ?? provider.defaultModel
  }
  /// The reasoning last used with this model, dropping levels it no longer has.
  public func options(in provider: ModelProvider, model: String) -> [String: String] {
    let descriptors = provider.models.first { $0.id == model }?.optionDescriptors ?? []
    return (options[provider.id + "/" + model] ?? [:]).filter { key, value in
      descriptors.contains { descriptor in
        descriptor.id == key && descriptor.options?.contains { $0.id == value } == true
      }
    }
  }

  // MARK: Account

  public func account(for agent: String, place: String) -> String? {
    accounts[place + "/" + agent]
  }
  public mutating func pick(account: String, for agent: String, place: String) {
    accounts[place + "/" + agent] = account
  }

  // MARK: Favorites

  public func isFavorite(_ model: String, agent: String) -> Bool {
    starred.contains(agent + "/" + model)
  }
  public mutating func toggleFavorite(_ model: String, agent: String) {
    let key = agent + "/" + model
    if isFavorite(model, agent: agent) {
      starred.removeAll { $0 == key }
    } else {
      starred.append(key)
    }
  }
  /// The starred models this catalog offers. The others wait for a computer that has them.
  public func favorites(in catalog: [ModelProvider]) -> [(
    provider: ModelProvider, model: ModelProvider.Model
  )] {
    starred.compactMap { key in
      for provider in catalog {
        if let model = provider.models.first(where: { provider.id + "/" + $0.id == key }) {
          return (provider, model)
        }
      }
      return nil
    }
  }

  // MARK: Repository

  public mutating func pick(project id: String, repository: String?, place: String) {
    projects[place] = id
    self.repository = repository.flatMap(RepositorySpelling.key)
  }
  /// The last repository where this place has it, else the last project picked here.
  public func project(in projects: [(id: String, repository: String?)], place: String) -> String? {
    if let repository {
      let same = projects.filter { $0.repository.flatMap(RepositorySpelling.key) == repository }
      // Several checkouts of it: the one picked here last.
      if let match = same.first(where: { $0.id == self.projects[place] }) ?? same.first {
        return match.id
      }
    }
    return projects.first { $0.id == self.projects[place] }?.id
  }
  /// `owner/repo` of the last repository, while the place's list is still loading.
  public var repositoryName: String? { repository.flatMap(RepositorySpelling.ownerAndName) }
}

/// How pickers name repositories, by the rule every client follows (`repository_labels` in
/// crates/protocol): `owner/repo`, then the project's own name in brackets where another reads the
/// same, or its path where that is the same too.
public enum RepositoryNames {
  public struct Entry: Sendable {
    public let name: String
    public let repository: String?
    public let path: String?
    public init(name: String, repository: String?, path: String? = nil) {
      self.name = name
      self.repository = repository
      self.path = path
    }
  }
  public static func labels(_ entries: [Entry]) -> [String] {
    let full = entries.map { $0.repository.flatMap(RepositorySpelling.ownerAndName) ?? $0.name }
    let twins = Dictionary(
      grouping: zip(full, entries), by: { $0.0.lowercased() }
    ).mapValues { $0.map { $0.1.name.lowercased() } }
    return zip(entries, full).map { entry, label in
      let names = twins[label.lowercased()] ?? []
      guard names.count > 1 else { return label }
      let own = entry.name.lowercased()
      let clear = own != label.lowercased() && names.filter { $0 == own }.count == 1
      return (clear ? entry.name : entry.path).map { "\(label) (\($0))" } ?? label
    }
  }
}
