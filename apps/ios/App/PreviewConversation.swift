#if DEBUG
  import SwiftUI
  import ZuseCore

  /// A sample chat in the Rust engine's transcript shape, so `--native-preview` exercises the same
  /// `CanonicalTranscript` → `ChatTimeline` path a connected computer does.
  enum PreviewConversation {
    static let screenshotPath = "/preview/uploads/0f3a9c1e-composer.png"

    /// Messages from elsewhere and what they carry, for `--badges-preview`.
    static func badgeEntries() -> [JSONValue] {
      let start = Int(Date().timeIntervalSince1970 * 1000) - 600_000
      let conflicts =
        "<context label=\"PR #370 · Merge conflicts\">\nPull request: https://github.com/northwind/atlas/pull/370\nBase: `main`\n\n- `src/preview.rs` was changed on both sides\n</context>\n\nRepair merge conflicts for PR #370 and run the relevant checks."
      let comments =
        "Please fix these.\n\nComments on the diff (each cites the file and line it belongs to; L = line number in the original file, R = in the changed file):\n- src/preview.rs:42 (R): Name this after what it returns.\n- src/preview.rs:57 (L): Why was this removed?"
      return [
        entry(
          "badge-1", "user", at: start,
          [
            text(
              "b1",
              "[Message from Zuse chat Release notes (b3c91f89). Reply to it with the Zuse `send_message` tool, chat b3c91f89-2267-4861-ad07-a014cddb7c8f.]\n\nThe preview fix is in. Can you check the notes before we ship?"
            )
          ]),
        entry("badge-2", "user", at: start + 60_000, [text("b2", conflicts)]),
        entry("badge-3", "user", at: start + 120_000, [text("b3", comments)]),
        entry(
          "badge-4", "user", at: start + 180_000,
          [
            part(
              "s4", "messageSource",
              [
                "source": .object([
                  "_tag": .string("github"),
                  "text": .string("It has merge conflicts with its base branch."),
                  "repository": .string("northwind/atlas"), "number": .number(370),
                  "url": .string("https://github.com/northwind/atlas/pull/370"),
                  "event": .string("conflict"),
                ])
              ]),
            text("b4", "Activity on pull request northwind/atlas#370: …"),
          ]),
      ]
    }

    /// A visual, pictures and a page in replies, for `--pictures-preview`.
    static func pictureEntries() -> [JSONValue] {
      let start = Int(Date().timeIntervalSince1970 * 1000) - 600_000
      let page = "\u{E200}visualize\u{E202}{\"path\":\"/preview/latency.html\"}\u{E201}"
      return [
        entry(
          "pictures-1", "user", at: start,
          [text("p1", "Show me the two layouts, and how latency looks this week.")]),
        entry(
          "pictures-2", "assistant", at: start + 2_000, duration: 41_000,
          [
            text(
              "p2",
              "Here is the wide layout:\n\n![The wide layout](/preview/wide.png)\n\nThe one it replaces, from the web:\n\n![Old layout](https://example.com/old.png)\n\nAnd the week as a page:\n\n\(page)"
            ),
            part(
              "p3", "visual",
              [
                "visualId": .string("preview:1"), "path": .string("/preview/v-visual.luau"),
                "title": .string("Latency this week"),
              ]),
            text("p4", "p95 fell on every day but Wednesday."),
          ]),
      ]
    }

    /// The sample page's source.
    static func page(at path: String) -> String? {
      guard path == "/preview/latency.html" else { return nil }
      return
        "<h2>Requests</h2><p>By the hour, on a sample day.</p><canvas id=\"c\" width=\"640\" height=\"200\" style=\"width:100%\"></canvas><p id=\"net\">Checking…</p><script>zuseCharts.paintColumns(document.getElementById('c').getContext('2d'), 640, 200, 10, [3, 6, 9, 4, 7], [137, 202, 33]); fetch('https://example.com').then(() => net.textContent = 'Reached the network', () => net.textContent = 'No network, as it should be')</script>"
    }

    /// Entries as `WatchDocMessages` sends them. `running` adds a turn still in progress.
    /// `streamed` grows the running reply's text, to simulate a turn streaming in.
    /// What the Lead says first.
    static func leadEntries(now: Date = Date()) -> [JSONValue] {
      let start = Int(now.timeIntervalSince1970 * 1000) - 120_000
      return [
        entry(
          "lead-hello", "assistant", at: start, duration: 9_000,
          [
            text(
              "l0",
              "Hi, I'm Lead. When one of your chats stops, I write the reply you would.\n\nFrom your recent replies:\n\n- You want it pushed once the checks pass\n- You merge yourself\n- You choose looks from pictures\n\nWhat did I get wrong?"
            )
          ])
      ]
    }
    static func entries(now: Date = Date(), running: Bool, streamed: String? = nil) -> [JSONValue] {
      let start = Int(now.timeIntervalSince1970 * 1000) - 3_600_000
      var entries: [JSONValue] = [
        entry(
          "turn-1", "user", at: start,
          [
            text(
              "t0",
              "The chat composer feels cramped on iPhone. Can you tighten it up and make sure the tests still pass? Here’s what I’m seeing:"
            ),
            part(
              "i0", "image",
              [
                "path": .string(screenshotPath), "name": .string("composer.png"),
                "mimeType": .string("image/png"),
              ]),
          ]),
        entry(
          "reply-1", "assistant", at: start + 2_000, duration: 48_000,
          [
            part(
              "r1", "reasoning",
              [
                "text": .string(
                  "The screenshot shows the action row wrapping under the text field. I should find where the composer is laid out, adjust the spacing, and keep every control at a 44-point touch target."
                )
              ]),
            text("n1", "I’ll start by finding where the composer is laid out."),
            tool(
              "s1", ["kind": .string("search"), "pattern": .string("struct Composer")],
              output:
                "App/Composer.swift:12: struct Composer: View {\nApp/ComposerActions.swift:4: struct ComposerActions: View {"
            ),
            tool(
              "f1", ["kind": .string("readFile"), "path": .string("App/Composer.swift")],
              output: "84 lines: input, attachment menu, model label and send control"),
            tool(
              "e1", ["kind": .string("editFile"), "path": .string("App/Composer.swift")],
              extra: [
                "diff": .object([
                  "path": .string("App/Composer.swift"),
                  "oldText": .string(
                    "HStack(spacing: 16) {\n  attachmentMenu\n  Spacer()\n  modelLabel\n  sendButton\n}\n.padding(.vertical, 14)"
                  ),
                  "newText": .string(
                    "HStack(spacing: 8) {\n  attachmentMenu\n  Spacer(minLength: 4)\n  modelLabel\n  sendButton\n}\n.padding(.vertical, 8)"
                  ),
                ]),
                "diffStats": .array([
                  .object([
                    "path": .string("App/Composer.swift"), "additions": .number(3),
                    "deletions": .number(3),
                  ])
                ]),
              ]),
            tool(
              "x1",
              ["kind": .string("exec"), "command": .string("swift test --filter ComposerTests")],
              output:
                "Test Suite 'ComposerTests' passed\n  ✓ testCompactLayout (0.12s)\n  ✓ testAttachmentMenu (0.08s)\n  ✓ testSendAndStop (0.10s)\nExecuted 3 tests, with 0 failures"
            ),
            text(
              "a1",
              """
              ### Composer tightened

              The action row now stays on one line up to the **XXL** text size, and every control keeps a 44-point touch target.

              - Halved the spacing between the attachment, model and send controls
              - Let the spacer shrink to 4 points before anything wraps
              - Trimmed the vertical padding from 14 to 8 points

              ```swift
              HStack(spacing: 8) {
                attachmentMenu
                Spacer(minLength: 4)
                modelLabel
                sendButton
              }
              ```

              | Check | Result |
              | --- | --- |
              | Composer tests | 3 passed |
              | Smallest touch target | 44 pt |
              | Wraps at XXL | No |
              """),
          ]),
        entry(
          "turn-2", "user", at: start + 600_000,
          [text("t0", "Nice. Can you also run the full suite and the snapshot tests?")]),
        entry(
          "reply-2", "assistant", at: start + 602_000, duration: 21_000,
          [
            tool(
              "x2", ["kind": .string("exec"), "command": .string("swift test")],
              output: "Executed 214 tests, with 0 failures (38.2s)"),
            tool(
              "g2", ["kind": .string("glob"), "pattern": .string("**/*.snap")],
              output: "12 files"),
            tool(
              "x3", ["kind": .string("exec"), "command": .string("bun run snapshots")],
              output: "error: the snapshot server isn’t running on port 4005", error: true),
            text(
              "a2",
              "The full suite passes: **214 tests**, no failures. The snapshot run couldn’t start because its server isn’t running, so nothing was compared. Start it with `bun run snapshot-server` and I’ll run them again."
            ),
            part("err", "error", ["message": .string("Snapshot server unavailable on port 4005.")]),
          ]),
      ]
      // `--agents-preview`: a turn whose agents are done, and one whose are still working.
      if ProcessInfo.processInfo.arguments.contains("--agents-preview") {
        let start = Int(now.timeIntervalSince1970 * 1000) - 60_000
        func agent(
          _ id: String, _ title: String, _ status: String, model: String? = nil, note: String? = nil
        ) -> JSONValue {
          var extra: [String: JSONValue] = [
            "subagentStatus": .string(status), "subagentRef": .string("preview--sub--\(id)"),
          ]
          extra["subagentTail"] = note.map(JSONValue.string)
          return tool(
            id,
            [
              "kind": .string("unknown"), "name": .string("Agent: \(title)"),
              "input": model.map { .object(["model": .string($0)]) } ?? .null,
            ], resolved: status != "running", extra: extra)
        }
        entries += [
          entry(
            "turn-a", "user", at: start, [text("t0", "Find out why sign-in is slow on phones.")]),
          entry(
            "reply-a", "assistant", at: start + 1_000, duration: 64_000,
            [
              agent("a1", "Profile the sign-in request", "done"),
              text("a2", "The server answers in 80 ms, so the wait is on the phone."),
            ]),
          entry("turn-b", "user", at: start + 70_000, [text("t0", "Check every step of it.")]),
          entry(
            "reply-b", "assistant", at: start + 71_000, status: "streaming",
            [
              tool("b0", ["kind": .string("search"), "pattern": .string("signIn")], output: "9"),
              agent("b1", "Trace what the app loads before its first screen", "done"),
              agent(
                "b2", "Measure the keychain and network calls", "running", model: "opus",
                note: "Reading SessionStore.swift"),
              agent("b3", "Try it on an older phone", "failed"),
              agent("b4", "Compare with last month’s release", "running"),
            ]),
        ]
        return entries
      }
      // The App Store's screenshots end on the finished work.
      if ProcessInfo.processInfo.arguments.contains("--store-preview") { entries.removeLast(2) }
      if running {
        let live = Int(now.timeIntervalSince1970 * 1000) - 14_000
        entries += [
          entry(
            "turn-3", "user", at: live - 1_000,
            [text("t0", "Start the snapshot server and run them again.")]),
          entry(
            "reply-3", "assistant", at: live, status: "streaming",
            [
              part(
                "r3", "reasoning",
                [
                  "text": .string(
                    "Start the server in the background, wait for the port, then run the snapshots."
                  )
                ]),
              tool(
                "x4",
                ["kind": .string("exec"), "command": .string("bun run snapshot-server &")],
                output: "Listening on http://127.0.0.1:4005"),
              tool(
                "x5", ["kind": .string("exec"), "command": .string("bun run snapshots")],
                resolved: false),
            ] + (streamed.map { [text("s1", $0)] } ?? [])),
        ]
      }
      return entries
    }

    static let cloudPrompt = "Add a dark mode to the pricing page and open a pull request"

    /// The sample cloud chat once its computer is up: working, or finished.
    static func cloudEntries(now: Date = Date(), finished: Bool) -> [JSONValue] {
      let start = Int(now.timeIntervalSince1970 * 1000) - (finished ? 96_000 : 12_000)
      let diff: [String: JSONValue] = [
        "diffStats": .array([
          .object([
            "path": .string("src/styles/theme.css"), "additions": .number(38),
            "deletions": .number(4),
          ])
        ])
      ]
      var parts = [
        text("n1", "I’ll look at how the page gets its colors first."),
        tool(
          "s1", ["kind": .string("search"), "pattern": .string("--color")], output: "14 matches"),
        tool(
          "f1", ["kind": .string("readFile"), "path": .string("src/pages/pricing.tsx")],
          output: "168 lines"),
        tool(
          "e1", ["kind": .string("editFile"), "path": .string("src/styles/theme.css")],
          resolved: finished, extra: finished ? diff : [:]),
      ]
      if finished {
        parts += [
          tool(
            "x1", ["kind": .string("exec"), "command": .string("bun test")], output: "42 passed"),
          text(
            "a1",
            "The pricing page now follows your device’s light or dark setting, and the pull request is open.\n\n- The plan cards, table and buttons all have dark colors\n- Text contrast passes on every plan\n- All **42 tests** pass"
          ),
        ]
      }
      return [
        entry("cloud-1", "user", at: start, [text("t0", cloudPrompt)]),
        entry(
          "cloud-2", "assistant", at: start + 1_000, duration: finished ? 84_000 : nil,
          status: finished ? "complete" : "streaming", parts),
      ]
    }

    private static func entry(
      _ id: String, _ role: String, at created: Int, duration: Int? = nil,
      status: String = "complete", _ parts: [JSONValue]
    ) -> JSONValue {
      var value: [String: JSONValue] = [
        "id": .string(id), "role": .string(role), "parts": .array(parts),
        "createdAt": .number(Double(created)), "deviceId": .string("preview-mac"),
        "status": .string(status),
      ]
      if let duration { value["durationMs"] = .number(Double(duration)) }
      return .object(value)
    }
    private static func part(_ id: String, _ kind: String, _ fields: [String: JSONValue])
      -> JSONValue
    {
      var value = fields
      value["id"] = .string(id)
      value["kind"] = .string(kind)
      return .object(value)
    }
    private static func text(_ id: String, _ body: String) -> JSONValue {
      part(id, "text", ["text": .string(body)])
    }
    private static func tool(
      _ id: String, _ call: [String: JSONValue], output: String? = nil, resolved: Bool = true,
      error: Bool = false, extra: [String: JSONValue] = [:]
    ) -> JSONValue {
      var fields: [String: JSONValue] = [
        "call": .object(call), "resolved": .bool(resolved), "isError": .bool(error),
      ]
      if let output { fields["output"] = .string(output) }
      fields.merge(extra) { $1 }
      return part(id, "tool", fields)
    }
  }

  /// Runs the sample visual in previews, where there is no computer to.
  @MainActor enum PreviewVisuals {
    static let host: VisualHost? =
      ProcessInfo.processInfo.arguments.contains("--pictures-preview") ? Host() : nil

    private final class Host: VisualHost {
      private var trees: AsyncThrowingStream<JSONValue, Error>.Continuation?
      private var revision = 0
      func open(chatID: String, visualID: String) async throws
        -> AsyncThrowingStream<JSONValue, Error>
      {
        let (stream, trees) = AsyncThrowingStream<JSONValue, Error>.makeStream()
        self.trees = trees
        revision = 0
        try send()
        return stream
      }
      func call(_ method: String, _ params: [String: JSONValue]) async throws -> JSONValue {
        if method == "ControlVisual" {
          revision += 1
          try send()
          return .null
        }
        return try JSONValue(json: Data(PreviewVisuals.drawing.utf8))
      }
      private func send() throws {
        trees?.yield(
          .object([
            "version": .number(1), "lease": .string("preview"),
            "revision": .number(Double(revision)),
            "tree": try JSONValue(json: Data(PreviewVisuals.tree.utf8)),
          ]))
      }
    }

    private static let tree = """
      {"kind":{"Stack":{"axis":"Vertical","gap":14,"children":[
        {"kind":{"Text":{"size":"Lg","weight":"Semibold","spans":[{"text":"Latency this week"}]}}},
        {"kind":{"Text":{"size":"Sm","color":{"token":"Muted"},"spans":[{"text":"Before and "},{"text":"after","weight":"Bold","color":{"token":"Accent"}}]}}},
        {"kind":{"Tabs":{"options":["Light","Dark"],"value":"Dark","on_change":0}}},
        {"kind":{"Image":{"asset":"wide.png","alt":"The card","height":140}}},
        {"kind":{"Stack":{"axis":"Horizontal","gap":16,"justify":"Between","children":[
          {"kind":{"Stat":{"value":"158 ms","label":"p95 latency","delta":"-8%","tone":{"token":"Success"}}}},
          {"kind":{"Stat":{"value":"99.95%","label":"uptime"}}}]}}},
        {"kind":{"Chart":{"kind":"Bar","height":160,"x":["Mon","Tue","Wed","Thu"],"format":{"unit":"ms"},"series":[
          {"name":"p95","values":[182,175,190,168]},{"name":"p50","values":[92,88,95,84]}]}}},
        {"kind":{"Chart":{"kind":"Line","height":120,"x":["Mon","Tue","Wed","Thu"],"series":[
          {"name":"Errors","color":{"token":"Danger"},"values":[4,2,7,1]}]}}},
        {"kind":{"Slider":{"label":"Window","value":3,"min":1,"max":7,"step":1,"on_change":1}}},
        {"kind":{"Stack":{"axis":"Horizontal","gap":12,"align":"Center","children":[
          {"kind":{"Toggle":{"label":"Grid","value":true,"on_change":2}}},
          {"kind":{"Button":{"label":"Reset","primary":true,"on_click":3}}},
          {"kind":{"Button":{"label":"Compare","on_click":4}}}]}}},
        {"kind":"Rule"},
        {"kind":{"Table":{"columns":[{"label":"Day"},{"label":"p95","align":"End"},{"label":"Change","align":"End"}],"rows":[
          [{"kind":{"Text":{"spans":[{"text":"Mon"}]}}},{"kind":{"Text":{"spans":[{"text":"182"}]}}},{"kind":{"Text":{"spans":[{"text":"-4%"}]}}}],
          [{"kind":{"Text":{"spans":[{"text":"Tue"}]}}},{"kind":{"Text":{"spans":[{"text":"175"}]}}},{"kind":{"Text":{"spans":[{"text":"-7%"}]}}}]]}}},
        {"kind":{"Grid":{"columns":2,"gap":8,"children":[
          {"kind":{"Text":{"spans":[{"text":"First column"}]}}},{"kind":{"Text":{"spans":[{"text":"Second column"}]}}}]}}},
        {"kind":{"Canvas":{"height":80,"draw":5}}},
        {"kind":{"Scene":{}}},
        {"kind":{"Link":{"label":"Read more","url":"https://example.com"}}}]}}}
      """
    private static let drawing = """
      {"revision":0,"commands":[
        {"Fill":{"points":[[10,10],[120,10],[120,60],[10,60]],"color":{"token":"Accent","alpha":0.3}}},
        {"Stroke":{"points":[[10,70],[300,20]],"color":{"token":{"Chart":1}},"width":2,"dash":4}},
        {"Text":{"x":170,"y":60,"text":"Drawn by the script","align":"Center","baseline":"Center","color":{"token":"Text"}}}]}
      """
  }

  /// Stand-in pictures for attachments in previews, drawn instead of read from a computer.
  @MainActor enum PreviewImages {
    static func image(for path: String) -> NativeImage? {
      guard path.hasPrefix("/preview/") else { return nil }
      let renderer = ImageRenderer(
        content: Group {
          if path.contains("pricing") {
            SamplePricing(version: path)
          } else {
            SampleScreenshot(width: path.contains("wide") ? 640 : 200)
          }
        })
      renderer.scale = 2
      #if os(macOS)
        return renderer.nsImage
      #else
        return renderer.uiImage
      #endif
    }
  }

  /// One of three pricing pages, for the Lead's card that asks which to finish.
  private struct SamplePricing: View {
    let version: String
    var body: some View {
      let bold = version.contains("bold")
      let split = version.contains("split")
      let ink: Color = bold || split ? .white : Color(white: 0.09)
      Group {
        if bold {
          VStack(spacing: 14) {
            Text("One plan. Everything in it.").font(.system(size: 18))
            Text("$24").font(.system(size: 110, weight: .heavy))
              .foregroundStyle(Color(red: 1, green: 0.5, blue: 0.45))
            Text("a month, for every shop you run").font(.system(size: 16))
          }
        } else if split {
          HStack(spacing: 40) {
            Text("Sell more,\nworry less").font(.system(size: 44, weight: .bold))
            VStack(alignment: .leading, spacing: 10) {
              Text("Growth").font(.system(size: 18, weight: .semibold))
              Text("$24").font(.system(size: 50, weight: .bold))
              Text("3 shops · Chat help").font(.system(size: 15))
            }
            .padding(26).background(.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 18))
          }
        } else {
          VStack(alignment: .leading, spacing: 22) {
            Text("Simple pricing").font(.system(size: 30, weight: .bold))
            HStack(spacing: 14) {
              ForEach(["$0", "$24", "$60"], id: \.self) { price in
                VStack(alignment: .leading, spacing: 12) {
                  Text(price).font(.system(size: 34, weight: .bold))
                  RoundedRectangle(cornerRadius: 3).fill(ink.opacity(0.15))
                    .frame(width: 90, height: 8)
                  RoundedRectangle(cornerRadius: 3).fill(ink.opacity(0.15))
                    .frame(width: 70, height: 8)
                }
                .frame(width: 150, height: 150)
                .overlay { RoundedRectangle(cornerRadius: 14).strokeBorder(ink.opacity(0.12)) }
              }
            }
          }
        }
      }
      .foregroundStyle(ink)
      .frame(width: 640, height: 400)
      .background(
        bold
          ? Color(red: 0.05, green: 0.05, blue: 0.09)
          : split
            ? Color(red: 0.03, green: 0.2, blue: 0.16) : Color(red: 0.98, green: 0.97, blue: 0.95))
    }
  }

  /// A small drawing of a cramped composer, for the sample chat's attachment.
  private struct SampleScreenshot: View {
    let width: CGFloat
    var body: some View {
      ZStack {
        LinearGradient(
          colors: [
            Color(red: 0.16, green: 0.18, blue: 0.24), Color(red: 0.08, green: 0.09, blue: 0.12),
          ],
          startPoint: .top, endPoint: .bottom)
        VStack(alignment: .leading, spacing: 10) {
          ForEach(0..<3) { index in
            RoundedRectangle(cornerRadius: 4).fill(.white.opacity(0.14))
              .frame(width: [150, 110, 130][index], height: 8)
          }
          Spacer()
          VStack(alignment: .leading, spacing: 8) {
            RoundedRectangle(cornerRadius: 4).fill(.white.opacity(0.35)).frame(
              width: 120, height: 8)
            HStack(spacing: 14) {
              Circle().fill(.white.opacity(0.25)).frame(width: 18)
              Spacer()
              Capsule().fill(.white.opacity(0.25)).frame(width: 46, height: 14)
              Circle().fill(Color(red: 0.55, green: 0.79, blue: 0.13)).frame(width: 22)
            }
          }
          .padding(10)
          .background(.white.opacity(0.1), in: RoundedRectangle(cornerRadius: 14))
        }
        .padding(16)
      }
      .frame(width: width, height: 200)
    }
  }
#endif
