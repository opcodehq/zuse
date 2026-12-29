import SwiftUI
import ZuseCore

extension WorkspaceModel {
  /// The chat a link from the lock screen or a widget names, once a list has it.
  func linkedChat(_ id: String) -> Sharing.Chat.Place? {
    let cloud = cloudChats.first { $0.sessionID == id || $0.initialSessionId == id }
    if let cloud { return .cloud(cloud) }
    return (listedSessions + listedAddedSessions).first { $0.id == id }.map { .computer($0) }
  }
}

#if os(iOS)
  import ActivityKit
  import WidgetKit
  import ZuseProgress
  import ZuseWidgetLook

  /// Running chats on the lock screen and in the widgets, right while Zuse is closed too. This
  /// registers the phone with the account's server, which pushes what changes, and asks each
  /// computer to report its chats there. Their titles are closed with a key only this phone and
  /// the computer have.
  @MainActor @Observable final class LiveProgress {
    /// Where pushes to the app arrive.
    private(set) static weak var current: LiveProgress?

    var on: Bool { didSet { if on != oldValue { settingsChanged() } } }
    /// Off: pictures come without titles.
    var showsNames: Bool { didSet { if showsNames != oldValue { settingsChanged() } } }
    /// Whether the server can push to iPhones; nil until it said so.
    private(set) var offered: Bool?

    @ObservationIgnored private unowned let workspace: WorkspaceModel
    @ObservationIgnored private var pushToken: String?
    @ObservationIgnored private var startToken: String?
    @ObservationIgnored private var activity: (id: String, token: String?)?
    @ObservationIgnored private var syncing: Task<Void, Never>?
    @ObservationIgnored private var outdated = false
    /// Connections whose computer reports to this phone.
    @ObservationIgnored private var followed = Set<ObjectIdentifier>()
    private let settings = UserDefaults.standard

    init(_ workspace: WorkspaceModel) {
      self.workspace = workspace
      on = settings.object(forKey: "progress.on") as? Bool ?? true
      showsNames = settings.object(forKey: "progress.names") as? Bool ?? true
      Self.current = self
      #if DEBUG
        if ProgressPreview.enabled {
          ProgressPreview.start()
          return
        }
      #endif
      for activity in Activity<ProgressAttributes>.activities { follow(activity) }
      Task { [weak self] in
        for await started in Activity<ProgressAttributes>.activityUpdates { self?.follow(started) }
      }
      Task { [weak self] in
        for await token in Activity<ProgressAttributes>.pushToStartTokenUpdates {
          self?.startToken = token.hexadecimal
          self?.refresh()
        }
      }
    }

    // MARK: What happens

    /// Registers whatever changed, and gets the picture as it is now.
    func refresh() {
      outdated = true
      guard syncing == nil else { return }
      syncing = Task {
        while outdated {
          outdated = false
          await sync()
        }
        syncing = nil
      }
    }
    func registered(_ token: Data) {
      pushToken = token.hexadecimal
      refresh()
    }
    /// A push arrived.
    func received(_ update: ProgressUpdate) async {
      guard on, workspace.account.signedIn else { return }
      await show(update)
    }
    /// A computer is connected and can be asked for its chats.
    func connected(_ place: ComputerConnection) {
      guard on, isRegistered else { return }
      Task { await follow(place) }
    }
    /// Leaves nothing of the account on the lock screen. Offline, the server learns it from
    /// Apple with its next push.
    func signOut() async {
      await clear()
      guard isRegistered else { return }
      let removal = Task { try? await unregister() }
      let limit = Task {
        try? await Task.sleep(for: .seconds(3))
        removal.cancel()
      }
      await removal.value
      limit.cancel()
      isRegistered = false
    }
    private func settingsChanged() {
      settings.set(on, forKey: "progress.on")
      settings.set(showsNames, forKey: "progress.names")
      if !on {
        Task { await clear() }
      } else if !showsNames, let kept = ProgressStore.shared?.load() {
        // At once, and offline too: the server hears of it when it can.
        Task { await show(kept) }
      }
      refresh()
    }

    // MARK: The server and the computers

    /// This phone, to the server and to computers.
    private var phoneID: String {
      if let id = settings.string(forKey: "progress.phone") { return id }
      let id = UUID().uuidString
      settings.set(id, forKey: "progress.phone")
      return id
    }
    /// Kept, so a phone turned off while offline still leaves the server later.
    private var isRegistered: Bool {
      get { settings.bool(forKey: "progress.registered") }
      set { settings.set(newValue, forKey: "progress.registered") }
    }
    private var path: String { "/v1/cloud/phone-progress/phones/\(phoneID)" }

    private func sync() async {
      #if DEBUG
        if ProgressPreview.enabled { return offered = true }
      #endif
      guard workspace.account.signedIn, !workspace.clearingAccount else { return }
      do {
        guard on else {
          if isRegistered { try await unregister() }
          return
        }
        if offered != true {
          let setup = try await workspace.personalCloud.request("/v1/cloud/phone-progress")
          offered = setup["ios"].bool
        }
        guard offered == true else { return }
        // Its token comes back through `registered`.
        guard let pushToken else { return UIApplication.shared.registerForRemoteNotifications() }
        #if DEBUG
          let sandbox = true
        #else
          let sandbox = false
        #endif
        let answer = try await workspace.personalCloud.request(
          path, method: "PUT",
          body: .object([
            "platform": .string("ios"), "pushToken": .string(pushToken),
            "startToken": startToken.map(JSONValue.string) ?? .null,
            "activityToken": activity?.token.map(JSONValue.string) ?? .null,
            "sandbox": .bool(sandbox), "hideNames": .bool(!showsNames),
          ]))
        guard on, workspace.account.signedIn else { return }
        isRegistered = true
        await show(try answer.decode(ProgressUpdate.self))
        for place in workspace.connectedPlaces { await follow(place) }
      } catch let failure as ClientError where failure.status == 404 {
        // A server from before this.
        offered = false
      } catch {
        // The next look at the app tries again.
      }
    }
    private func unregister() async throws {
      for place in workspace.connectedPlaces {
        _ = try? await place.rpc?.call("FollowPhoneProgress", ["phone": .string(phoneID)])
      }
      followed = []
      _ = try await workspace.personalCloud.request(path, method: "DELETE")
      isRegistered = false
    }
    /// An older computer doesn't know the method; its chats stay off the lock screen.
    private func follow(_ place: ComputerConnection) async {
      guard !place.source.isCloud, let rpc = place.rpc, let key = ProgressKey.current(),
        followed.insert(ObjectIdentifier(rpc)).inserted
      else { return }
      _ = try? await rpc.call(
        "FollowPhoneProgress", ["phone": .string(phoneID), "key": .string(key.encoded)])
    }

    // MARK: On screen

    /// Puts an update in the widgets, and corrects a Live Activity that missed a push.
    private func show(_ update: ProgressUpdate) async {
      let update = showsNames ? update : update.withoutNames
      if let store = ProgressStore.shared {
        guard (try? store.keep(update)) != false else { return }
        WidgetCenter.shared.reloadAllTimelines()
      }
      let content = ActivityContent(
        state: update.picture, staleDate: update.date.addingTimeInterval(ProgressUpdate.stale))
      for activity in Activity<ProgressAttributes>.activities {
        guard [.active, .stale].contains(activity.activityState) else { continue }
        if update.picture.live {
          await activity.update(content)
        } else {
          await activity.end(
            content,
            dismissalPolicy: update.picture.chats.isEmpty
              ? .immediate : .after(.now.addingTimeInterval(ProgressUpdate.result)))
        }
      }
    }
    private func clear() async {
      UIApplication.shared.unregisterForRemoteNotifications()
      pushToken = nil
      ProgressStore.shared?.erase()
      ProgressKey.erase()
      WidgetCenter.shared.reloadAllTimelines()
      for activity in Activity<ProgressAttributes>.activities {
        await activity.end(nil, dismissalPolicy: .immediate)
      }
    }
    /// There is one Live Activity: a new one takes over from the last.
    private func follow(_ started: Activity<ProgressAttributes>) {
      activity = (started.id, nil)
      Task {
        for other in Activity<ProgressAttributes>.activities where other.id != started.id {
          await other.end(nil, dismissalPolicy: .immediate)
        }
        for await token in started.pushTokenUpdates where activity?.id == started.id {
          activity?.token = token.hexadecimal
          refresh()
        }
      }
      Task {
        for await state in started.activityStateUpdates
        where [.ended, .dismissed].contains(state) && activity?.id == started.id {
          activity = nil
        }
      }
    }
  }

  /// Receives what Apple's push service has for the app.
  final class Pushes: NSObject, UIApplicationDelegate {
    func application(
      _ application: UIApplication,
      didRegisterForRemoteNotificationsWithDeviceToken token: Data
    ) {
      LiveProgress.current?.registered(token)
    }
    func application(
      _ application: UIApplication, didReceiveRemoteNotification message: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
      guard let progress = message["progress"],
        let data = try? JSONSerialization.data(withJSONObject: progress),
        let update = try? JSONDecoder().decode(ProgressUpdate.self, from: data)
      else { return .noData }
      await LiveProgress.current?.received(update)
      return .newData
    }
  }

  extension Data {
    fileprivate var hexadecimal: String { map { String(format: "%02x", $0) }.joined() }
  }

  struct LiveProgressSettingsView: View {
    @Bindable var progress: LiveProgress
    let signedIn: Bool
    @Environment(\.openURL) private var openURL
    @State private var allowed = ActivityAuthorizationInfo().areActivitiesEnabled

    private var available: Bool { signedIn && progress.offered != false }
    private var about: String {
      if !signedIn { return "Sign in to see running chats on your lock screen." }
      if progress.offered == false { return "Zuse Cloud can’t send live progress yet." }
      return
        "How far your agents are, on your lock screen and in the widgets. Connect a computer here once to include its chats."
    }
    var body: some View {
      List {
        Section {
          ProgressCard(.sample(at: .now, names: progress.showsNames), asOf: nil, key: nil)
            .frame(height: 150).padding(9)
            .background(Look.card, in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            .listRowInsets(EdgeInsets()).listRowBackground(Color.clear)
            .allowsHitTesting(false)
            .opacity(progress.on && available ? 1 : 0.45)
            .accessibilityHidden(true)
        }
        Section {
          Toggle("Show running chats", isOn: $progress.on)
            .accessibilityIdentifier("progress-on")
        } footer: {
          Text(about)
        }
        .tint(AppTheme.accent)
        .disabled(!available)
        Section {
          Toggle("Show chat names", isOn: $progress.showsNames)
            .accessibilityIdentifier("progress-names")
        } footer: {
          Text("Anyone who sees your lock screen can read them.")
        }
        .tint(AppTheme.accent)
        .disabled(!available || !progress.on)
        if available, progress.on, !allowed {
          Section {
            Button {
              openURL(URL(string: UIApplication.openSettingsURLString)!)
            } label: {
              SettingsRow(
                title: "Turn on Live Activities",
                subtitle: "They are off for Zuse in your iPhone’s settings.", icon: "gear",
                subtitleLines: nil)
            }
          }
        }
      }
      .settingsList()
      .navigationTitle("Live progress").compactNavigationTitle()
      .task {
        for await enabled in ActivityAuthorizationInfo().activityEnablementUpdates {
          allowed = enabled
        }
      }
    }
  }

  #if DEBUG
    enum ProgressPreview {
      /// `--progress-preview` puts sample chats on the lock screen and in the widgets; with
      /// `--one-chat`, one.
      static var enabled: Bool {
        ProcessInfo.processInfo.arguments.contains("--progress-preview")
      }
      @MainActor static func start() {
        let alone = ProcessInfo.processInfo.arguments.contains("--one-chat")
        let picture = ProgressPicture.sample(at: .now, others: !alone)
        ProgressStore.shared?.erase()
        _ = try? ProgressStore.shared?.keep(ProgressUpdate(picture: picture, at: .now))
        WidgetCenter.shared.reloadAllTimelines()
        Task {
          for old in Activity<ProgressAttributes>.activities {
            await old.end(nil, dismissalPolicy: .immediate)
          }
          _ = try? Activity.request(
            attributes: ProgressAttributes(),
            content: ActivityContent(
              state: picture, staleDate: .now.addingTimeInterval(ProgressUpdate.stale)))
        }
      }
    }
  #endif
#endif
