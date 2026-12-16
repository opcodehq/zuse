import SwiftUI
import ZuseCore

/// A GitHub repository behind one of the open computer's projects.
struct PullRequestRepository: Hashable, Identifiable {
  let slug: String
  let project: String
  var id: String { slug }
}

/// Prefer the computer's `gh`. When disconnected, read through the signed-in account's
/// GitHub integration. Only the computer can watch or mutate pull requests.
@MainActor @Observable final class PullRequestStore {
  private let cloud: @MainActor () -> CloudClient?
  init(cloud: @escaping @MainActor () -> CloudClient? = { nil }) { self.cloud = cloud }

  var available: Bool { preview || rpc != nil || !repositories.isEmpty || usesGitHub }
  var usesGitHub: Bool { offline && cloud() != nil }
  private(set) var discoveryError: String?
  private(set) var needsRepositorySelection = false
  private var usingCloudCatalog = false
  private(set) var repositories: [PullRequestRepository] = []
  /// The repositories are being found, or are about to be.
  private(set) var resolvingRepositories = true
  /// Open pull requests across every repository, once counted.
  private(set) var openCount: Int?
  private(set) var preview = false
  /// Rows seen in a listing, by URL: the detail read has no opening date of its own.
  private(set) var known: [String: PullRequestListItem] = [:]
  private var rpc: RPCClient?
  private var archive: ArchiveStore?
  private static let catalog = "__prs:repositories"
  var offline: Bool { !preview && rpc == nil }

  /// Restore before dialing, even if the computer never answers.
  func restore(from archive: ArchiveStore) async {
    guard !preview, !Task.isCancelled, self.archive !== archive else { return }
    self.archive = archive
    guard let saved = try? await archive.load(Self.catalog).metadata,
      self.archive === archive, rpc == nil
    else { return }
    usingCloudCatalog = false
    needsRepositorySelection = false
    repositories = saved.array.compactMap { row in
      guard let slug = row["slug"].string, let project = row["project"].string else { return nil }
      return PullRequestRepository(slug: slug, project: project)
    }
    resolvingRepositories = false
  }

  /// A temporary drop is not a change of computer. Stop using the closed client,
  /// but keep the saved list accessible throughout retries.
  func disconnected() {
    // A failed redial must not interrupt GitHub discovery or active reads.
    guard !preview, rpc != nil || !tasks.isEmpty else { return }
    stop()
    guard rpc != nil else { return }
    rpc = nil
    connection += 1
    resolvingRepositories = false
  }

  /// Keep cloud responses out of the laptop archive: the GitHub account may be different
  /// from the computer's `gh` user. Never replay writes or local paths through this route.
  private func fallback(_ request: PullRequestCommands.Request, saved key: String?) async throws
    -> (value: JSONValue, saved: Bool)
  {
    let generation = connection
    var failure: Error = ClientError(
      "Not saved on this device. Reconnect your computer to load it.")
    if let cloud = cloud(), let body = request.githubReadBody {
      do {
        let value = try await cloud.request(
          "/v1/cloud/github/pull-requests/read", method: "POST", body: body)
        guard connection == generation, !Task.isCancelled else { throw CancellationError() }
        return (value, false)
      } catch is CancellationError {
        throw CancellationError()
      } catch { failure = error }
    }
    guard connection == generation, !Task.isCancelled else { throw CancellationError() }
    guard let key, let archive, let value = try? await archive.load(key).metadata else {
      throw failure
    }
    guard connection == generation, !Task.isCancelled else { throw CancellationError() }
    return (value, true)
  }
  private var tasks: [Task<Void, Never>] = []
  private var previewPages: [PullRequestFilter: [PullRequestListItem]] = [:]
  private var previewDetails: [String: PullRequestDetail] = [:]
  private var previewDiffs: [String: String] = [:]
  /// Bumped when a preview write changes a detail, so open pages re-read it.
  private(set) var previewRevision = 0

  // MARK: Connection

  /// Reads through this client from now on. What is known stays until it answers, so a
  /// reconnect doesn't empty the screen.
  func attach(_ client: RPCClient) {
    stop()
    tasks.append(
      Task { [weak self] in
        guard await client.canonical else { return }
        guard let self, !Task.isCancelled else { return }
        self.rpc = client
        // Never fan out a cloud installation's catalog to a reconnected computer.
        if self.usingCloudCatalog {
          self.repositories = []
          self.usingCloudCatalog = false
          self.resolvingRepositories = true
        }
        self.needsRepositorySelection = false
        self.discoveryError = nil
        self.connection += 1
      })
  }
  private var connection = 0
  /// Changes with each connection and computer, for screens to `prepare` again.
  var connectionID: [Int] { [ObjectIdentifier(self).hashValue, connection] }
  /// The connection the repositories were last found over.
  private var resolvedConnection = -1
  /// Finds the computer's repositories, once per connection. Asking costs a lookup per project,
  /// so only a screen that shows pull requests asks.
  func prepare() async {
    guard available, !preview, resolvedConnection != connection else { return }
    // Shared by the screens that ask, and kept going when one of them closes.
    if resolving == nil {
      resolving = Task { [weak self] in
        await self?.resolveRepositories()
        if !Task.isCancelled { self?.resolving = nil }
      }
    }
    await resolving?.value
  }
  private var resolving: Task<Void, Never>?

  private func stop() {
    for task in tasks { task.cancel() }
    tasks = []
    resolving?.cancel()
    resolving = nil
  }
  /// The selected workspace changed: what its GitHub connection listed goes with it. A
  /// connected computer's own repositories stay.
  func cloudChanged() {
    guard !preview, rpc == nil else { return }
    // Not `stop`: a computer may be attaching right now.
    resolving?.cancel()
    resolving = nil
    connection += 1
    resolvingRepositories = false
    guard usingCloudCatalog else { return }
    usingCloudCatalog = false
    needsRepositorySelection = false
    discoveryError = nil
    repositories = []
    openCount = nil
  }
  func detach() {
    stop()
    rpc = nil
    guard !preview else { return }
    archive = nil
    known = [:]
    connection += 1
    usingCloudCatalog = false
    needsRepositorySelection = false
    discoveryError = nil
    resolvingRepositories = true
    repositories = []
    openCount = nil
  }

  private func call(_ request: PullRequestCommands.Request) async throws -> JSONValue {
    guard let rpc else { throw ClientError("Connect to your computer to see pull requests.") }
    let value = try await rpc.call(request.method, request.payload)
    guard self.rpc === rpc, !Task.isCancelled else { throw CancellationError() }
    return value
  }

  /// Every local project's GitHub repository, in project order, without duplicates.
  func resolveRepositories() async {
    guard !preview else { return }
    guard let rpc else {
      await discoverGitHubRepositories()
      return
    }
    resolvingRepositories = true
    defer { resolvingRepositories = false }
    do {
      let identity = try await rpc.call("EngineInfo")
      let spaces = try await rpc.spaces.rows().filter {
        identity["deviceId"].string == nil || $0["deviceId"] == identity["deviceId"]
      }
      var found: [PullRequestRepository] = []
      var failed = false
      for space in spaces {
        guard let path = space["path"].string, !path.isEmpty else { continue }
        guard self.rpc === rpc, !Task.isCancelled else { return }
        guard let reply = try? await call(PullRequestCommands.repository(cwd: path)) else {
          failed = true
          continue
        }
        guard let slug = reply.string, PullRequestLink.validRepository(slug),
          !found.contains(where: { $0.slug.lowercased() == slug.lowercased() })
        else { continue }
        found.append(
          PullRequestRepository(
            slug: slug,
            project: space["name"].string ?? URL(fileURLWithPath: path).lastPathComponent))
      }
      guard self.rpc === rpc, !Task.isCancelled else { return }
      // A dropped connection during discovery must not erase the last good catalog.
      if failed && !repositories.isEmpty { return }
      repositories = found
      resolvedConnection = connection
      let rows = found.map { repository in
        JSONValue.object([
          "slug": .string(repository.slug), "project": .string(repository.project),
        ])
      }
      try? await archive?.saveMetadata(.array(rows), sessionID: Self.catalog)
    } catch {
      // Projects stay unknown; the list explains how to add one.
    }
  }

  /// Prefer the computer's saved project scope. With no previous discovery, use the
  /// authorized installation catalog, not a running workspace or a local checkout.
  private func discoverGitHubRepositories() async {
    guard repositories.isEmpty, let cloud = cloud() else { return }
    let generation = connection
    resolvingRepositories = true
    discoveryError = nil
    defer { if generation == connection { resolvingRepositories = false } }
    do {
      let catalog = try await cloud.request("/v1/cloud/github")
      guard generation == connection, !Task.isCancelled, repositories.isEmpty else { return }
      let found = catalog["repositories"].array.compactMap { row -> PullRequestRepository? in
        guard let slug = row["nameWithOwner"].string, PullRequestLink.validRepository(slug) else {
          return nil
        }
        return PullRequestRepository(slug: slug, project: slug)
      }
      // Avoid issuing a request per repository for a large organization on first launch.
      usingCloudCatalog = true
      needsRepositorySelection = found.count > 10
      repositories = found
      if !found.isEmpty { resolvedConnection = connection }
    } catch {
      guard generation == connection, !Task.isCancelled else { return }
      discoveryError = PullRequestErrorText.readable(error)
    }
  }

  func setOpenCount(_ count: Int) {
    if !preview { openCount = count }
  }

  func refreshOpenCount(cached: Bool = false) async {
    guard !preview, !offline, !repositories.isEmpty else { return }
    var total = 0
    for repository in repositories {
      guard let page = try? await page(repository.slug, filter: .all, cached: cached) else {
        return
      }
      total += page.value.totalCount ?? page.value.items.count
    }
    openCount = total
  }

  // MARK: Reads

  /// One page for one repository.
  func page(
    _ repository: String, filter: PullRequestFilter, after: String? = nil, refresh: Bool = false,
    cached: Bool = false
  ) async throws -> (value: PullRequestPage, saved: Bool) {
    let page: PullRequestPage
    var saved = false
    if preview {
      try await Task.sleep(for: .milliseconds(150))
      let items = (previewPages[filter] ?? []).filter { $0.repository == repository }
      page = PullRequestPage(items: items, totalCount: items.count)
    } else {
      let key = "__prs:list:\(repository):\(filter.rawValue)"
      let request = try PullRequestCommands.listPage(
        repository: repository, filter: filter, after: after, refresh: refresh, cached: cached)
      if offline {
        let result = try await fallback(request, saved: after == nil ? key : nil)
        var first = try result.value.decode(PullRequestPage.self)
        saved = result.saved
        if saved { first.nextCursor = nil }
        page = first
      } else {
        let value = try await call(request)
        page = try value.decode(PullRequestPage.self)
        if after == nil { try? await archive?.saveMetadata(value, sessionID: key) }
      }
    }
    if known.count > 2000 { known.removeAll() }
    for item in page.items { known[item.url] = item }
    return (page, saved)
  }

  func detail(_ link: PullRequestLink, refresh: Bool = false) async throws
    -> (value: PullRequestDetail, saved: Bool)
  {
    if preview {
      guard let detail = previewDetails[link.url] else {
        throw ClientError("This pull request isn’t in the preview.")
      }
      return (detail, false)
    }
    let key = "__prs:detail:\(link.url)"
    let request = PullRequestCommands.detail(link, refresh: refresh)
    if offline {
      let result = try await fallback(request, saved: key)
      return (try result.value.decode(PullRequestDetail.self), result.saved)
    }
    let value = try await call(request)
    let detail = try value.decode(PullRequestDetail.self)
    try? await archive?.saveMetadata(value, sessionID: key)
    return (detail, false)
  }

  /// Live snapshots of one pull request. Previews never change on their own.
  func watch(_ link: PullRequestLink) async throws -> AsyncThrowingStream<PullRequestFrame, Error> {
    if preview {
      return AsyncThrowingStream { _ in }
    }
    guard let rpc else { throw ClientError("Connect to your computer to see pull requests.") }
    let request = PullRequestCommands.watch(link)
    let values = try await rpc.stream(request.method, request.payload)
    return AsyncThrowingStream { continuation in
      let task = Task {
        do {
          for try await value in values { continuation.yield(PullRequestFrame(value)) }
          continuation.finish()
        } catch { continuation.finish(throwing: error) }
      }
      continuation.onTermination = { _ in task.cancel() }
    }
  }

  func diff(_ link: PullRequestLink, head: String, base: String) async throws
    -> [PullRequestDiffFile]
  {
    let patch: String
    if preview {
      try await Task.sleep(for: .milliseconds(150))
      patch = previewDiffs[link.url] ?? ""
    } else {
      let key = "__prs:diff:\(link.url)"
      let revision = "\(base)..\(head)"
      if offline {
        let result = try await fallback(
          PullRequestCommands.diff(link, head: head, base: base), saved: key)
        guard let text = (result.saved ? result.value[revision] : result.value).string else {
          throw ClientError("Reconnect your computer to load this revision.")
        }
        patch = text
      } else {
        patch = try await call(PullRequestCommands.diff(link, head: head, base: base)).string ?? ""
        if patch.utf8.count <= 2_000_000 {
          try? await archive?.saveMetadata(.object([revision: .string(patch)]), sessionID: key)
        }
      }
    }
    return await Task.detached(priority: .userInitiated) { PullRequestDiff.parse(patch) }.value
  }

  /// The pull request for a chat's checkout and branch, resolved on the chat's computer.
  func checkoutPullRequest(chatID: String) async -> PullRequestCheckoutSummary? {
    guard let rpc, available, !preview else { return nil }
    guard let chat = try? await rpc.chats.row(chatID),
      let cwd = chat["cwd"].string, !cwd.isEmpty
    else { return nil }
    var payload: [String: JSONValue] = ["cwd": .string(cwd)]
    if let branch = chat["branch"].string, !branch.isEmpty { payload["branch"] = .string(branch) }
    guard let status = try? await rpc.snapshot("WatchCheckoutChangeRequest", payload) else {
      return nil
    }
    return PullRequestCheckoutSummary.from(status: status)
  }

  // MARK: Writes (explicit user actions, sent once)

  func comment(_ link: PullRequestLink, body: String) async throws -> PullRequestComment {
    let request = try PullRequestCommands.comment(link, body: body)
    if preview {
      let comment = PullRequestComment(
        id: UUID().uuidString, viewerDidAuthor: true, author: PullRequestActor(login: "you"),
        body: body, createdAt: ISO8601DateFormatter().string(from: Date()))
      previewDetails[link.url]?.comments.append(comment)
      return comment
    }
    return try await PullRequestCommands.post(request) { [weak self] method, payload in
      guard let rpc = await self?.rpc else { throw ClientError("The connection is unavailable.") }
      return try await rpc.call(method, payload)
    }
  }

  /// Returns GitHub's reason when it declined.
  func update(_ link: PullRequestLink, _ update: PullRequestUpdate, head: String) async throws
    -> String?
  {
    let request = try PullRequestCommands.update(link, update, head: head)
    if preview {
      try await Task.sleep(for: .milliseconds(600))
      applyPreview(update, to: link.url)
      return nil
    }
    return try await PullRequestCommands.send(request) { [weak self] method, payload in
      guard let rpc = await self?.rpc else { throw ClientError("The connection is unavailable.") }
      return try await rpc.call(method, payload)
    }
  }

  // MARK: Preview

  #if DEBUG
    /// `--loading-preview`: pull requests for a computer whose repositories are still resolving.
    func loadLoadingPreview() {
      preview = true
      resolvingRepositories = true
    }
    func loadPreview(
      repositories: [PullRequestRepository], pages: [PullRequestFilter: [PullRequestListItem]],
      details: [String: PullRequestDetail], diffs: [String: String]
    ) {
      preview = true
      self.repositories = repositories
      previewPages = pages
      previewDetails = details
      previewDiffs = diffs
      openCount = pages[.all]?.count
      for item in pages.values.flatMap({ $0 }) { known[item.url] = item }
    }
  #endif

  private func applyPreview(_ update: PullRequestUpdate, to url: String) {
    guard var detail = previewDetails[url] else { return }
    switch update {
    case .merge: detail.state = .merged
    case .enableAutoMerge(let method): detail.autoMergeMethod = method.rawValue.uppercased()
    case .disableAutoMerge: detail.autoMergeMethod = nil
    case .markReady: detail.isDraft = false
    }
    previewDetails[url] = detail
    previewRevision += 1
  }
}
