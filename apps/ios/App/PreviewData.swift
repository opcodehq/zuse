#if DEBUG
  import Foundation
  import ZuseAgentWidgets
  import ZuseCore

  extension WorkspaceModel {
    static func previewModelCatalog() throws -> [ModelProvider] {
      let json =
        #"{"providers":{"Preview":{"displayName":"OpenAI · sample","defaultModelId":"sample-balanced","models":[{"id":"sample-balanced","label":"GPT-6.1 Sol","optionDescriptors":[{"id":"reasoning","kind":"select","defaultId":"medium","options":[{"id":"low","label":"Low"},{"id":"medium","label":"Medium"},{"id":"high","label":"High"},{"id":"max","label":"Max"}]}]},{"id":"sample-fast","label":"GPT-6.1 mini"},{"id":"sample-reasoning","label":"o3"},{"id":"sample-code","label":"o4-mini"}]},"sample-anthropic":{"displayName":"Anthropic · sample","models":[{"id":"sample-sonnet","label":"Claude Sonnet 4"},{"id":"sample-opus","label":"Claude Opus 4"}]},"sample-google":{"displayName":"Google · sample","models":[{"id":"sample-pro","label":"Gemini 2.5 Pro"},{"id":"sample-flash","label":"Gemini 2.5 Flash"}]}}}"#
      return try ModelProvider.parse(JSONDecoder().decode(JSONValue.self, from: Data(json.utf8)))
    }
    static let previewLogins = ["Personal", "Work"].enumerated().map { index, name in
      AgentLogin(id: "sample-\(index)", agent: "Preview", name: name, active: index == 0)
    }
    func choosePreviewModel(_ model: String) {
      guard ProcessInfo.processInfo.arguments.contains("--native-preview"),
        let current = selectedSession,
        (try? Self.previewModelCatalog().flatMap(\.models).contains { $0.id == model }) == true
      else { return }
      let updated = SessionRow(
        id: current.id, projectId: current.projectId, title: current.title,
        providerId: (try? Self.previewModelCatalog().first {
          $0.models.contains { $0.id == model }
        }?.id) ?? current.providerId, model: model, worktreeId: current.worktreeId,
        threadId: current.threadId)
      selectedSession = updated
      if let index = sessions.firstIndex(where: { $0.id == current.id }) {
        sessions[index] = updated
      }
    }
    func loadPreview(selected: SessionRow? = nil) throws {
      if let old = selectedSession, selected != nil { keepSessionPage(old.id) }
      let session =
        selected
        ?? SessionRow(
          id: "preview", projectId: "preview-project",
          title: ProcessInfo.processInfo.arguments.contains("--conversation-preview")
            ? "Compact composer" : "Native chat preview",
          providerId: "Preview", model: "sample-balanced", worktreeId: nil)
      selectedSession =
        ProcessInfo.processInfo.arguments.contains("--home-preview") && selected == nil
        ? nil : session
      sessions = [session]
      chatSettings = selectedSession.map {
        ChatSettings(chat: $0.id, access: AccessLevel.standard, reasoning: nil)
      }
      if ProcessInfo.processInfo.arguments.contains("--home-preview") {
        sessions = [
          "Polish the mobile navigation", "Review authentication changes", "Add workspace search",
          "Fix reconnect after sleep", "Simplify the chat composer",
        ].enumerated().map { index, title in
          SessionRow(
            id: "preview-\(index)", projectId: "preview-project", title: title,
            providerId: "Preview", model: "sample-balanced", worktreeId: nil)
        }
        sessions.append(
          SessionRow(
            id: "preview-5", projectId: "preview-website", title: "Refresh the pricing page",
            providerId: "sample-anthropic", model: "sample-sonnet", worktreeId: nil))
        // Enough older chats that the first project shows "Show N more".
        sessions += [
          "Move settings into one sheet", "Trim the onboarding copy",
          "Profile the transcript scroll performance on older devices",
        ].enumerated().map { index, title in
          SessionRow(
            id: "preview-\(index + 6)", projectId: "preview-project", title: title,
            providerId: "Preview", model: "sample-balanced", worktreeId: nil)
        }
        if ProcessInfo.processInfo.arguments.contains("--panes-preview") {
          // The first chat has two more sessions.
          focused?.addedSessions = [
            ("preview-session", "Dark mode for pricing"), ("preview-new-session", "New chat"),
          ].map { id, title in
            SessionRow(
              id: id, projectId: "preview-project", title: title, providerId: "Preview",
              model: "sample-balanced", worktreeId: nil, threadId: "preview-0")
          }
        }
        archivedSessions = [
          SessionRow(
            id: "preview-archived", projectId: "preview-project", title: "Try the old sidebar",
            providerId: "Preview", model: "sample-balanced", worktreeId: nil)
        ]
      }
      projects = [ProjectRow(id: "preview-project", name: "Atlas")]
      if ProcessInfo.processInfo.arguments.contains("--home-preview") {
        // Two checkouts named "zuse" from different owners (so both read `owner/repo`), and a
        // website whose Zuse Cloud chats join its section.
        let store = ProcessInfo.processInfo.arguments.contains("--store-preview")
        let sample = Self.previewOwner
        projects = [
          ProjectRow(
            id: "preview-project", name: store ? "atlas" : "zuse", repositoryId: "commit:5e1f0c2a",
            remoteRepository: "github.com/\(sample)/\(store ? "atlas" : "zuse")"),
          ProjectRow(
            id: "preview-website", name: "website", repositoryId: "commit:9b7d41e3",
            remoteRepository: "github.com/\(sample)/website"),
          ProjectRow(
            id: "preview-fork", name: store ? "mobile" : "zuse", repositoryId: "commit:a83c77d0",
            remoteRepository: "github.com/\(sample)\(store ? "/mobile" : "-fork/zuse")"),
        ]
        sessions += [
          SessionRow(
            id: "preview-fork-0", projectId: "preview-fork", title: "Port the sidebar grouping",
            providerId: "Preview", model: "sample-balanced", worktreeId: nil),
          SessionRow(
            id: "preview-fork-1", projectId: "preview-fork", title: "Tidy the release notes",
            providerId: "Preview", model: "sample-balanced", worktreeId: nil),
        ]
        cloudChats = Self.previewHomeCloudChats()
      }
      if ProcessInfo.processInfo.arguments.contains("--intern-preview")
        || ProcessInfo.processInfo.arguments.contains("--lead-preview")
      {
        loadInternPreview()
      }
      if ProcessInfo.processInfo.arguments.contains("--home-preview") {
        // Minutes since each sample chat's last message, for the list's order and ages.
        let ago = [
          "preview-0": 4, "preview-1": 130, "preview-2": 1_500, "preview-3": 4_400,
          "preview-4": 20_000, "preview-5": 55, "preview-6": 30_000, "preview-7": 45_000,
          "preview-8": 70_000, "preview-archived": 30_000, "preview-fork-0": 300,
          "preview-fork-1": 9_000,
        ]
        interns.loadPreviewActivity(
          ago.mapValues { Date(timeIntervalSinceNow: -60 * Double($0)) },
          running: ["preview-0": .working, "preview-5": .awaitingInput, "preview-1": .errored])
      }
      selectedProject = projects.first
      let arguments = ProcessInfo.processInfo.arguments
      // Long transcripts use the legacy record shape, which older hosts still send.
      let count = arguments.contains("--large-transcript") ? 10_000 : 0
      // Replies many screens tall, among questions of a line.
      let tall = arguments.contains("--tall-replies")
      var messages: [JSONValue] = (0..<count).map { index in
        let user = index % 3 == 0
        let text =
          user
          ? "Review the changes for task \(index)."
          : """
          ### Task \(index)
          The implementation keeps **stable message identities** while history loads.

          ```swift
          let result = try await client.connect()
          ```

          | Check | Result |
          | --- | --- |
          | Transcript | Ready |

          Next, verify the updated behavior on iPhone and iPad.
          """
        return .object([
          "id": .string("preview-\(index)"), "sessionId": .string(session.id),
          "role": .string(user ? "user" : "assistant"),
          "content": .object([
            "_tag": .string(user ? "user" : "assistant"),
            "text": .string(
              tall && !user ? Array(repeating: text, count: 8).joined(separator: "\n\n") : text),
          ]),
          "createdAt": .string("2026-10-18T00:00:00Z"),
        ])
      }
      if ProcessInfo.processInfo.arguments.contains("--visual-preview") {
        messages = [
          .object([
            "id": .string("visual"), "sessionId": .string(session.id), "role": .string("assistant"),
            "content": .object([
              "_tag": .string("ui_spec"), "version": .number(1),
              "spec": .string(
                """
                summary = Stat("Completed tasks", "12", "Native rendering")
                chart = BarChart("Build checks", [{label: "Passed", value: 12}, {label: "Pending", value: 2}], "checks")
                root = Card([summary, chart, Steps([{label: "Review changes", status: "done"}, {label: "Run simulator", status: "active"}])], "Project overview")
                """),
            ]), "createdAt": .string("2026-10-18T00:00:00Z"),
          ])
        ]
      }
      if ProcessInfo.processInfo.arguments.contains("--widget-preview") {
        messages = try AgentWidget.previews.enumerated().map { index, widget in
          let json = String(decoding: widget, as: UTF8.self)
          let quoted = String(decoding: try JSONEncoder().encode(json), as: UTF8.self)
          return .object([
            "id": .string("widget-\(index)"), "sessionId": .string(session.id),
            "role": .string("assistant"),
            "content": .object([
              "_tag": .string("ui_spec"), "version": .number(1),
              "spec": .string("root = PhoneWidget(\(quoted))"),
            ]), "createdAt": .string("2026-10-18T00:00:00Z"),
          ])
        }
      }
      if ProcessInfo.processInfo.arguments.contains("--diagram-preview") {
        messages = [
          .object([
            "id": .string("diagram"), "sessionId": .string(session.id),
            "role": .string("assistant"),
            "content": .object([
              "_tag": .string("assistant"),
              "text": .string(
                """
                ### Native diagram preview
                ```mermaid
                flowchart LR
                  A[Ready] --> B[Complete]
                ```
                """),
            ]), "createdAt": .string("2026-10-18T00:00:00Z"),
          ])
        ]
      }
      let legacy =
        arguments.contains("--large-transcript") || arguments.contains("--visual-preview")
        || arguments.contains("--diagram-preview") || arguments.contains("--widget-preview")
      if legacy {
        try transcript.apply(
          .object([
            "kind": .string("snapshot"), "sessionId": .string(session.id),
            "throughVersion": .number(0),
            "projection": .object(["messages": .array(messages), "status": .string("idle")]),
          ]), sessionID: session.id)
      } else {
        // Every other chat preview goes through the same path as a connected computer.
        let streaming = arguments.contains("--streaming-preview")
        ZuseTrace.log("preview", "arguments \(arguments.dropFirst().joined(separator: " "))")
        let running = arguments.contains("--running-preview") || streaming
        var fold = CanonicalTranscript()
        try fold.apply(
          .object([
            "reset": .array(
              arguments.contains("--badges-preview")
                ? PreviewConversation.badgeEntries()
                : arguments.contains("--pictures-preview")
                  ? PreviewConversation.pictureEntries()
                  : session.id == Self.previewLeadChat
                    ? PreviewConversation.leadEntries()
                    : selected?.threadId == nil
                      ? PreviewConversation.entries(running: running)
                      : session.id == "preview-session"
                        ? PreviewConversation.cloudEntries(finished: true) : [])
          ]))
        transcript = Transcript()
        // `--approval-preview`: the agent waits to be allowed a command.
        let approval: [JSONValue] =
          arguments.contains("--approval-preview")
          ? [
            .object([
              "_tag": .string("Permission"), "id": .string("approval"),
              "request": .object([
                "id": .string("approval"),
                "kind": .object([
                  "_tag": .string("Bash"), "command": .string("bun run deploy --preview"),
                ]),
              ]),
            ])
          ] : []
        transcript.replaceCanonical(
          fold.messages(sessionID: session.id), interactions: fold.interactions + approval)
        if running {
          transcript.applyCanonicalRuntime(
            .object([
              "chatId": .string(session.id), "status": .string("working"),
              "updatedAt": .string(Date().formatted(.iso8601)),
            ]), sessionID: session.id)
        }
        if streaming {
          // The running reply grows every 300 ms, like a live turn, to exercise scrolling
          // while rows change height.
          let sessionID = session.id
          Task { [weak self] in
            var words = ""
            for step in 1...200 {
              try? await Task.sleep(for: .milliseconds(300))
              words += (step % 7 == 0 ? "\n\n" : "") + "streamed word \(step) "
              var fold = CanonicalTranscript()
              try? fold.apply(
                .object([
                  "reset": .array(PreviewConversation.entries(running: true, streamed: words))
                ]))
              guard let self, self.selectedSession?.id == sessionID else { return }
              self.transcript.replaceCanonical(
                fold.messages(sessionID: sessionID), interactions: fold.interactions)
            }
          }
        }
      }
      connectionState = "Preview · offline"
      // `--empty-preview`: a computer with nothing on it yet; no chats, Interns or pull requests.
      if arguments.contains("--empty-preview") {
        sessions = []
        archivedSessions = []
        selectedSession = nil
        interns.loadPreview(interns: [], chats: [:], running: [:], files: [:], events: [:])
        pullRequests.loadPreview(
          repositories: [PullRequestRepository(slug: "acme/web", project: "web")], pages: [:],
          details: [:], diffs: [:])
      }
      // `--loading-preview`: the same computer while its first lists are still arriving.
      if arguments.contains("--loading-preview") {
        sessions = []
        archivedSessions = []
        projects = []
        selectedSession = nil
        interns.loadLoadingPreview()
        pullRequests.loadLoadingPreview()
        connectionState = "Synchronizing…"
      }
      // `--connection-preview=<connecting|reconnecting|attention>`: how a computer that is
      // starting up, dropping out or unreachable looks.
      if let state = arguments.first(where: { $0.hasPrefix("--connection-preview=") })?
        .dropFirst(21)
      {
        switch state {
        case "attention":
          connectionProblem =
            "Your computer didn’t answer. Check that it’s awake and Zuse is open."
          connectionState = "Connection needs attention"
        case "reconnecting":
          connectionState = "Offline · reconnecting"
        default:
          sessions = []
          projects = []
          selectedSession = nil
          connectionState = "Connecting…"
        }
      }
      // `--cloud-startup-preview=<waiting|machine|agent|slow|failed|working|done|waking|
      // loading>`: a cloud chat that was just created and is coming up, stuck or failed; at work;
      // finished; waking with its conversation saved here, or without it.
      if let stage = arguments.first(where: { $0.hasPrefix("--cloud-startup-preview=") })?
        .dropFirst(24)
      {
        let launch: [Substring: (phase: String, seconds: Double)] = [
          "waiting": ("allocating", 2), "machine": ("booting", 6),
          "agent": ("syncing-repository", 14),
          "slow": ("booting", 58), "failed": ("failed", 40),
        ]
        projects = [ProjectRow(id: session.projectId, name: "acme/web")]
        selectedSession = SessionRow(
          id: session.id, projectId: session.projectId,
          title: launch[stage] == nil ? "Dark mode for pricing" : "New chat",
          providerId: session.providerId, model: session.model, worktreeId: nil)
        transcript = Transcript()
        switch stage {
        case _ where launch[stage] != nil:
          previewLaunch(PreviewConversation.cloudPrompt, sessionID: session.id)
          let (phase, seconds) = launch[stage] ?? ("booting", 0)
          previewCloudStartup = .launching(
            CloudStartupProgress(
              workspace: .object([
                "startupPhase": .string(phase == "failed" ? "booting" : phase),
                "allocationRecovery": phase == "failed"
                  ? .object([
                    "state": .string("rejected"), "operationId": .string("op"),
                    "retryAvailable": .bool(true),
                  ]) : .null,
              ]), repository: "acme/web",
              agent: "Codex"), since: Date(timeIntervalSinceNow: -seconds))
        case "loading":
          previewCloudStartup = .waking
          connectionState = "Synchronizing…"
        default:
          var fold = CanonicalTranscript()
          let working = stage == "working"
          try fold.apply(
            .object(["reset": .array(PreviewConversation.cloudEntries(finished: !working))]))
          transcript.replaceCanonical(
            fold.messages(sessionID: session.id), interactions: fold.interactions)
          if working {
            transcript.applyCanonicalRuntime(
              .object([
                "chatId": .string(session.id), "status": .string("working"),
                "updatedAt": .string(Date().formatted(.iso8601)),
              ]), sessionID: session.id)
          }
          previewCloudStartup = stage == "waking" ? .waking : nil
        }
      }
      if ProcessInfo.processInfo.arguments.contains("--model-picker-preview") {
        draft = "Review the changes"
      }
      // `--cloud-chats-preview`: cloud chats loaded independently of any computer. Pair with
      // `--connection-preview=connecting` to show them while a computer is still connecting;
      // on its own it shows a cloud-only list with no computer connected.
      if arguments.contains("--cloud-chats-preview") {
        cloudChats = Self.previewCloudChats()
        if !arguments.contains(where: { $0.hasPrefix("--connection-preview=") }) {
          sessions = []
          archivedSessions = []
          projects = []
          selectedSession = nil
          connectionState = "Not connected"
        }
      }
    }

    /// Sample Zuse Cloud chats for `--cloud-chats-preview`, decoded through the same path as the
    /// cloud API so they render exactly like live ones: workspace rows carry only a project id,
    /// and the projects list names their repositories.
    private static func previewWorkspace(
      _ id: String, project: String, title: String, branch: String?, state: String,
      desired: String = "ready", minutesAgo: Int
    ) -> JSONValue {
      let now = Int(Date().timeIntervalSince1970 * 1000)
      return .object([
        "workspaceId": .string("ws-" + id), "projectId": .string(project),
        "chatId": .string("c-" + id), "initialSessionId": .string("s-" + id),
        "title": .string(title), "branch": branch.map(JSONValue.string) ?? .null,
        "state": .string(state), "desiredState": .string(desired),
        "runtimeState": .string(state == "ready" ? "online" : "offline"),
        "lastActivityAt": .number(Double(now - minutesAgo * 60_000)),
      ])
    }

    /// `--home-preview`'s Zuse Cloud chats: two on the website the computer has checked out (so
    /// they share its section), one archived, and one on a repository only Zuse Cloud has.
    /// An owner nobody on GitHub has, so samples show no one's picture.
    private static let previewOwner = "atlas-sample-workspace"
    static func previewHomeCloudChats() -> [CloudChat] {
      let sample = previewOwner
      let rows = [
        previewWorkspace(
          "home-1", project: "proj_site", title: "Ship the pricing page", branch: "pricing",
          state: "ready", desired: "ready", minutesAgo: 12),
        previewWorkspace(
          "home-2", project: "proj_site", title: "Tighten the signup form", branch: nil,
          state: "paused", desired: "paused", minutesAgo: 95),
        previewWorkspace(
          "home-3", project: "proj_site", title: "Retire the old blog", branch: nil,
          state: "archived", desired: "archived", minutesAgo: 9_000),
        previewWorkspace(
          "home-4", project: "proj_api", title: "Add rate limits to the public API",
          branch: "rate-limits", state: "provisioning", desired: "ready", minutesAgo: 2),
      ]
      let projects = try? JSONValue.array([
        .object([
          "projectId": .string("proj_site"), "displayName": .string("\(sample)/website"),
          "repositoryIdentity": .string("github.com/\(sample)/website"),
        ]),
        .object([
          "projectId": .string("proj_api"), "displayName": .string("\(sample)/api"),
          "repositoryIdentity": .string("github.com/\(sample)/api"),
        ]),
      ]).decode([CloudProject].self)
      return (try? CloudClient.chats(rows, projects: projects, scope: .all)) ?? []
    }

    static func previewCloudChats() -> [CloudChat] {
      var rows = [
        previewWorkspace(
          "1", project: "proj_web", title: "Ship the pricing page", branch: "pricing-refresh",
          state: "ready", minutesAgo: 12),
        previewWorkspace(
          "2", project: "proj_api", title: "Investigate the webhook retries", branch: nil,
          state: "paused", minutesAgo: 95),
        previewWorkspace(
          "3", project: "proj_web", title: "Tighten the signup form", branch: "signup-copy",
          state: "paused", desired: "paused", minutesAgo: 2_900),
        previewWorkspace(
          "4", project: "proj_api", title: "Add rate limits to the public API",
          branch: "rate-limits", state: "provisioning", minutesAgo: 2),
        // A branch Zuse Cloud named on its own, which the list never shows.
        previewWorkspace(
          "5", project: "proj_web", title: "Fix the flaky checkout test",
          branch: "cloud-5c4156c6d7c1", state: "ready", minutesAgo: 40),
      ]
      // Older chats on acme/web, so its section shows "Show N more".
      rows += [
        "Translate the landing page", "Compress the hero images", "Audit the cookie banner",
        "Add dark mode to the docs", "Clean up unused routes",
      ].enumerated().map { index, title in
        previewWorkspace(
          "web-\(index)", project: "proj_web", title: title, branch: nil, state: "ready",
          minutesAgo: 1_440 * (index + 3))
      }
      let projects = try? JSONValue.array([
        .object([
          "projectId": .string("proj_web"), "displayName": .string("acme/web"),
          "repositoryIdentity": .string("github.com/acme/web"),
        ]),
        .object([
          "projectId": .string("proj_api"), "displayName": .string("acme/api"),
          "repositoryIdentity": .string("github.com/acme/api"),
        ]),
      ]).decode([CloudProject].self)
      return (try? CloudClient.chats(rows, projects: projects, scope: .all)) ?? []
    }

    /// Sample Interns for `--intern-preview`: one busy release coordinator and one paused one.
    private static let previewLeadChat = "zapper-lead-0"
    /// `--lead-preview`: the Lead with three chats waiting, one with pictures to choose from.
    private static func previewLead(_ config: InternConfig, now: Int64) -> Intern {
      func card(
        _ chat: Int, _ title: String, _ ask: String, _ reply: String, ago: Int64,
        images: [LeadImage] = []
      ) -> LeadCase {
        LeadCase(
          id: "card-\(chat)", chatId: "preview-\(chat)", title: title, ask: ask, images: images,
          reply: reply, stoppedAt: now - ago * 60_000)
      }
      return Intern(
        id: Lead.internID, revision: 1, config: config, status: .active,
        coordinatorChatId: previewLeadChat,
        lead: Lead(
          mode: .ask,
          cases: [
            card(
              3, "Fix reconnect after sleep",
              "The reconnect fix is done and its tests pass. It wants to push.",
              "Yes, push it. Don't merge yet", ago: 42),
            card(
              5, "Refresh the pricing page",
              "It made three versions of the pricing page. Which one should it finish?",
              "Go with Quiet", ago: 9,
              images: ["Quiet", "Bold", "Split"].map {
                LeadImage(
                  name: $0, path: "/preview/pricing-\($0.lowercased())", reply: "Go with \($0)")
              }),
            card(
              2, "Add workspace search",
              "Search is 7 times faster, but the search box still uses the old index.",
              "Yes, switch it over", ago: 3),
          ]))
    }
    func loadInternPreview() {
      let now = Int64(Date().timeIntervalSince1970 * 1000)
      let minute: Int64 = 60_000
      func worker(_ id: String, _ objective: String, queue: Int? = nil) -> InternWorker {
        InternWorker(
          chatId: "intern-worker-" + id, deviceId: "preview-mac", spaceId: "preview-project",
          objective: objective, queuePosition: queue)
      }
      func activity(
        _ id: String, _ kind: String, _ text: String, ago: Int64, actor: String? = nil
      ) -> InternIssueActivity {
        InternIssueActivity(
          id: id, actor: actor, createdAt: now - ago * minute, kind: kind, text: text)
      }
      func config(_ name: String, _ purpose: String, _ mascot: String, _ color: String)
        -> InternConfig
      {
        InternConfig(
          name: name, purpose: purpose, homeDeviceId: "preview-mac",
          repositories: [InternRepository(deviceId: "preview-mac", spaceId: "preview-project")],
          coordinatorModel: InternModel(harness: "claude-code", model: "claude-sonnet-4"),
          workerDeviceId: "preview-mac", maxConcurrentWorkers: 3, maxFollowups: 3,
          avatar: InternAvatar(mascot: mascot, color: color))
      }
      let release = Intern(
        id: "release", revision: 42, activityRevision: 9,
        config: config(
          "Release lead",
          "Get Zuse 2.4 out the door: keep main green, land the open fixes and write the release notes.",
          "bolt", "teal"),
        status: .active, coordinatorChatId: "intern-release-2",
        previousCoordinatorChats: ["intern-release-0"],
        workers: [
          worker("search", "Speed up workspace search on large repositories"),
          worker("sync", "Fix the flaky sync test on CI"),
          worker("notes", "Draft the 2.4 release notes"),
          worker("onboarding", "Tighten the first-run onboarding copy"),
          worker("icons", "Update the app icons for the new brand", queue: 1),
        ],
        decisions: [
          InternDecision(
            id: "ship-date", question: "Ship 2.4 today, or wait for the Windows build to pass?"),
          InternDecision(id: "changelog", question: "Use the new changelog format?", answer: "Yes"),
        ],
        issues: [
          InternIssue(
            id: "minimum-macos", number: 3,
            details: InternIssueDetails(
              title: "Raise the minimum macOS version to 15", status: .done, owner: .intern),
            createdAt: now - 2_880 * minute, updatedAt: now - 1_440 * minute),
          InternIssue(
            id: "search", number: 5,
            details: InternIssueDetails(
              title: "Workspace search is slow on large repositories", status: .inReview,
              owner: .thread(chatId: "intern-worker-search")),
            createdAt: now - 600 * minute, updatedAt: now - 35 * minute,
            threads: ["intern-worker-search"],
            pullRequests: [
              InternIssuePullRequest(
                url: "https://github.com/zuse-dev/zuse/pull/418",
                title: "Index workspace files once")
            ]),
          InternIssue(
            id: "flaky-sync", number: 7,
            details: InternIssueDetails(
              title: "Sync test flakes on CI",
              description:
                "`sync_resumes_after_restart` fails about one run in five on the Linux runners.\n\nThe failure always follows a file-watcher event that lands before the first snapshot.",
              status: .inProgress, priority: .urgent, assigned: true, labels: ["ci", "sync"],
              owner: .thread(chatId: "intern-worker-sync"),
              doneCriteria: "Ten consecutive green runs on the Linux runners."),
            createdAt: now - 300 * minute, updatedAt: now - 4 * minute,
            threads: ["intern-worker-sync"],
            pullRequests: [
              InternIssuePullRequest(
                url: "https://github.com/zuse-dev/zuse/pull/421",
                title: "Wait for the first snapshot before watching files")
            ],
            activity: [
              activity("a1", "created", "Created the issue", ago: 300, actor: "intern-release-2"),
              activity(
                "a2", "thread", "Started thread · In progress", ago: 290, actor: "intern-release-2"
              ),
              activity(
                "a3", "workerReport",
                "Worker update\nReproduced the flake: the test races the file watcher.", ago: 4,
                actor: "intern-worker-sync"),
            ]),
          InternIssue(
            id: "release-notes", number: 8,
            details: InternIssueDetails(
              title: "Release notes for 2.4",
              description:
                "Cover the new Interns page, faster search and the reconnect fixes. Keep it under 300 words.",
              status: .needsYou, priority: .high, dueDate: "2026-11-28", labels: ["release"],
              owner: .user, doneCriteria: "Notes approved and published on the changelog."),
            createdAt: now - 180 * minute, updatedAt: now - 12 * minute,
            threads: ["intern-worker-notes"],
            activity: [
              activity("b1", "created", "Created the issue", ago: 180, actor: "intern-release-2"),
              activity(
                "b2", "question",
                "Should the notes mention the pricing change, or save it for the blog post?\n\nRecommendation: save it for the blog post so the notes stay about the product.",
                ago: 12, actor: "intern-release-2"),
            ]),
          InternIssue(
            id: "icons", number: 9,
            details: InternIssueDetails(
              title: "Refresh the app icons for the new brand", status: .inProgress,
              owner: .thread(chatId: "intern-worker-icons")),
            createdAt: now - 90 * minute, updatedAt: now - 20 * minute,
            threads: ["intern-worker-icons"]),
          InternIssue(
            id: "crash-audit", number: 10,
            details: InternIssueDetails(
              title: "Audit crash reports from 2.3", status: .todo, priority: .low, assigned: true,
              owner: .intern),
            createdAt: now - 60 * minute, updatedAt: now - 60 * minute),
        ])
      let docs = Intern(
        id: "docs", revision: 7,
        config: config(
          "Docs gardener", "Keep the user guide in step with every release.", "squire", "violet"),
        status: .paused, coordinatorChatId: "intern-docs-0",
        workers: [worker("guide", "Document the Interns page")])
      let titles: [String: String] = [
        "intern-worker-search": "Speed up workspace search",
        "intern-worker-sync": "Fix flaky sync test",
        "intern-worker-notes": "Draft 2.4 release notes",
        "intern-worker-onboarding": "Tighten onboarding copy",
        "intern-worker-guide": "Document the Interns page",
        "intern-release-2": "Release lead", "intern-release-0": "Release lead · planning",
        "intern-docs-0": "Docs gardener", Self.previewLeadChat: "Lead",
      ]
      var chats: [String: InternChatInfo] = [:]
      for (id, title) in titles {
        chats[id] = InternChatInfo(
          title: title, spaceId: "preview-project", harness: "Preview", model: "sample-balanced",
          archived: false,
          lastMessagePreview: id == "intern-release-2"
            ? "Main is green again. Two threads are running and one needs your call on the release notes."
            : nil,
          lastMessageAt: id == "intern-worker-onboarding" ? nil : Date().addingTimeInterval(-600))
      }
      // Ordinary chats get ages too, so the Chats list reads like a live one.
      for (index, minutes) in [4.0, 50, 180, 1_500, 4_400, 13_000].enumerated() {
        chats["preview-\(index)"] = InternChatInfo(
          spaceId: index == 5 ? "preview-website" : "preview-project", harness: "claude-code",
          archived: false,
          lastMessageAt: Date().addingTimeInterval(-minutes * 60))
      }
      let notes = """
        # Release notes in progress

        ## Blockers
        - **Windows build** fails at code signing about half the time.
        - The sync test flake is reproduced; a fix is on CI.

        ## Ready
        - Search is 7x faster on the monorepo (PR #418).
        - Reconnect after sleep is fixed.

        | Check | Status |
        | --- | --- |
        | macOS | Green |
        | Linux | Green |
        | Windows | Flaky |
        """
      let files: [InternFile] = [
        InternFile(path: "INSTRUCTIONS.md", version: 1, content: release.config.purpose),
        InternFile(
          path: "INSTRUCTIONS.md", version: 2,
          content:
            "# Release lead\n\nGet Zuse 2.4 out the door.\n\n- Keep `main` green; fix before you add.\n- One thread per issue, small pull requests.\n- Ask before anything that changes pricing or public copy."
        ),
        InternFile(path: "NOTES.md", version: 1, content: "# Notes\n\nStarted the 2.4 checklist."),
        InternFile(
          path: "NOTES.md", version: 2,
          content:
            "# Notes\n\n- Windows build is flaky on the signing step.\n- Search PR needs a benchmark."
        ),
        InternFile(path: "NOTES.md", version: 3, content: notes),
        InternFile(path: "DIGEST.md", version: 1, content: ""),
        InternFile(
          path: "DIGEST.md", version: 4,
          content:
            "# Digest\n\nTwo threads running, one queued. Waiting on you for the release-notes question and the ship date."
        ),
        InternFile(path: "WORKERS.md", version: 1, content: ""),
        InternFile(
          path: "WORKERS.md", version: 2,
          content:
            "# Thread rules\n\n- Open a draft pull request early.\n- Run `swift test` before reporting done."
        ),
      ]
      let events: [InternEvent] = [
        InternEvent(
          id: "e3", internId: "release", workerChatId: "intern-worker-search", kind: "settled",
          summary:
            "Opened PR #418 with the new search index. Benchmarks: 4.1 s → 0.6 s on the monorepo.",
          acknowledged: true),
        InternEvent(
          id: "e2", internId: "release", workerChatId: "intern-worker-notes", kind: "needsInput",
          summary: "Drafted the 2.4 notes. Waiting on whether to include the pricing change.",
          acknowledged: false),
        InternEvent(
          id: "e1", internId: "release", workerChatId: "intern-worker-sync", kind: "settled",
          summary:
            "Reproduced the flake: the sync test races the file watcher. Pushed a fix that waits for the first snapshot; CI is running.",
          acknowledged: false),
      ]
      // Opening a chat reloads the preview; keep changes made on the Intern screens.
      if !interns.preview {
        interns.loadPreview(
          interns: [release, docs],
          lead: ProcessInfo.processInfo.arguments.contains("--lead-preview")
            ? Self.previewLead(config("Lead", "", "hex", "violet"), now: now) : nil,
          chats: chats,
          running: ["intern-worker-sync": .working, "intern-worker-notes": .awaitingInput],
          files: ["release": files], events: ["release": events])
      }
      let rows = titles.map { id, title in
        SessionRow(
          id: id, projectId: "preview-project", title: title, providerId: "Preview",
          model: "sample-balanced", worktreeId: nil)
      }.sorted { $0.id < $1.id }
      sessions += rows.filter { row in !sessions.contains { $0.id == row.id } }
    }
  }
#endif
