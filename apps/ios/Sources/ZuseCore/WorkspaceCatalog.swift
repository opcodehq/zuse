import Foundation

public struct SessionRow: Codable, Identifiable, Hashable, Sendable {
  public let id: String
  public let projectId: String
  public let title: String
  public let providerId: String
  public let model: String
  public let worktreeId: String?
  /// The chat this is a further session of, sharing its checkout: one of desktop's chat tabs.
  public let threadId: String?
  public init(
    id: String, projectId: String, title: String, providerId: String, model: String,
    worktreeId: String?, threadId: String? = nil
  ) {
    self.id = id
    self.projectId = projectId
    self.title = title
    self.providerId = providerId
    self.model = model
    self.worktreeId = worktreeId
    self.threadId = threadId
  }
  public func with(providerId: String, model: String) -> SessionRow {
    SessionRow(
      id: id, projectId: projectId, title: title, providerId: providerId, model: model,
      worktreeId: worktreeId, threadId: threadId)
  }
}
public struct ProjectRow: Codable, Identifiable, Hashable, Sendable {
  public let id: String
  public let name: String
  /// The engine's repository identity for the folder (`Space.repositoryId`). Opaque:
  /// `commit:<sha>`, a remote as `host/owner/repo`, or `local:<hash>`. Nil outside git.
  /// Projects group by `remoteRepository` first (`RepositorySpelling.project`).
  public let repositoryId: String?
  /// The folder's `origin` remote as `host/owner/repo` (`Space.remoteRepository`), for naming
  /// the repository and its owner's picture. Nil outside git or without a remote.
  public let remoteRepository: String?
  /// The folder on its computer.
  public let path: String?
  public init(
    id: String, name: String, repositoryId: String? = nil, remoteRepository: String? = nil,
    path: String? = nil
  ) {
    self.id = id
    self.name = name
    self.repositoryId = repositoryId.flatMap { $0.isEmpty ? nil : $0 }
    self.remoteRepository = remoteRepository.flatMap { $0.isEmpty ? nil : $0 }
    self.path = path
  }
}

public enum SessionCatalog {
  public struct Result: Sendable {
    public let rows: [SessionRow]
    public let failedProjectIDs: [String]
  }
  private struct ProjectResult: Sendable {
    let id: String
    let rows: [SessionRow]?
  }
  /// Limit fan-out so a large project catalog cannot overwhelm a reconnecting runtime.
  public static func load(
    _ projectIDs: [String], fetch: @escaping @Sendable (String) async throws -> [SessionRow]
  ) async -> Result {
    await withTaskGroup(of: ProjectResult.self) { group in
      var iterator = projectIDs.makeIterator()
      func add(_ id: String) {
        group.addTask {
          do {
            try Task.checkCancellation()
            let rows = try await fetch(id)
            guard rows.allSatisfy({ $0.projectId == id }) else {
              throw ClientError("The runtime returned chats from another project.")
            }
            var seen = Set<String>()
            return ProjectResult(id: id, rows: rows.filter { seen.insert($0.id).inserted })
          } catch { return ProjectResult(id: id, rows: nil) }
        }
      }
      for _ in 0..<3 { if let id = iterator.next() { add(id) } }
      var results: [String: [SessionRow]] = [:]
      var failures: [String] = []
      for await result in group {
        if Task.isCancelled {
          group.cancelAll()
          break
        }
        if let rows = result.rows { results[result.id] = rows } else { failures.append(result.id) }
        if let next = iterator.next() { add(next) }
      }
      return Result(rows: projectIDs.flatMap { results[$0] ?? [] }, failedProjectIDs: failures)
    }
  }
}
