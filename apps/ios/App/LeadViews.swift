import SwiftUI
import ZuseCore

extension LeadMode {
  fileprivate var symbol: String {
    switch self {
    case .ask: return "questionmark.circle"
    case .auto: return "wand.and.stars"
    case .off: return "moon"
    }
  }
}

extension WorkspaceModel {
  /// Whether the lead's computer can take a command now.
  fileprivate var leadReachable: Bool { lead.preview || leadComputer?.connected == true }
}

/// "2 chats need you", or nil with none waiting.
private func waitingLine(_ count: Int) -> String? {
  count == 0 ? nil : count == 1 ? "1 chat needs you" : "\(count) chats need you"
}

/// How many chats wait for you, on the lead's rows.
private struct LeadCount: View {
  let count: Int
  var body: some View {
    if count > 0 {
      Text("\(count)").font(.system(size: 13, weight: .semibold)).monospacedDigit()
        .foregroundStyle(.white).padding(.horizontal, 7).frame(minWidth: 24, minHeight: 24)
        .background(AppTheme.userBubble, in: Capsule())
    }
  }
}

/// The lead's row, above the chats it looks after.
struct LeadRow: View {
  let store: InternStore
  /// The sidebar's plain row, instead of a card.
  var compact = false
  let open: () -> Void
  var body: some View {
    if let lead = store.lead, store.leadMode != .off {
      let waiting = store.leadCases.count
      let detail = waitingLine(waiting) ?? "You're all caught up"
      Button(action: open) {
        if compact {
          HStack(spacing: 12) {
            InternTile(intern: lead, size: 26)
            Text("Lead").font(.body).lineLimit(1)
            Spacer(minLength: 6)
            LeadCount(count: waiting)
          }
          .frame(minHeight: 30).contentShape(Rectangle())
        } else {
          let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
          HStack(spacing: 12) {
            InternTile(intern: lead, size: 40)
            VStack(alignment: .leading, spacing: 1) {
              Text("Lead").font(.system(size: 16, weight: .medium)).foregroundStyle(.primary)
              Text(detail).font(.system(size: 14)).foregroundStyle(.secondary).lineLimit(1)
            }
            Spacer(minLength: 8)
            LeadCount(count: waiting)
          }
          .padding(.horizontal, 12).padding(.vertical, 10)
          .background(AppTheme.card, in: shape)
          .overlay { shape.strokeBorder(AppTheme.hairline, lineWidth: 0.5) }
          .contentShape(shape)
        }
      }
      .buttonStyle(.plain)
      .accessibilityElement(children: .ignore)
      .accessibilityLabel("Lead, \(detail)").accessibilityAddTraits(.isButton)
      .accessibilityIdentifier("lead-row")
    }
  }
}

/// The head of the lead's chat: who it is, and how it works, which a tap changes.
struct LeadTitle: View {
  let workspace: WorkspaceModel
  let lead: Intern
  var body: some View {
    let store = workspace.lead
    let mode = store.leadMode ?? .off
    Menu {
      ForEach(LeadMode.allCases, id: \.self) { option in
        Toggle(
          isOn: Binding(
            get: { option == mode },
            set: { _ in if option != mode { Task { await store.setLeadMode(option) } } })
        ) {
          Text(option.label)
          Text(option.note)
          Image(systemName: option.symbol)
        }
      }
      .disabled(!workspace.leadReachable)
    } label: {
      HStack(spacing: 8) {
        InternTile(intern: lead, size: 30)
        VStack(alignment: .leading, spacing: 0) {
          Text("Lead").font(.system(size: 16, weight: .semibold)).foregroundStyle(.primary)
          HStack(spacing: 3) {
            Text(mode.label).font(.system(size: 12))
            Image(systemName: "chevron.down").font(.system(size: 8, weight: .bold))
          }
          .foregroundStyle(.secondary)
        }
      }
      .contentShape(Rectangle())
    }
    .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    .accessibilityLabel("Lead, \(mode.label)").accessibilityHint("Changes how it works")
    .accessibilityIdentifier("lead-mode")
  }
}

/// Who is waiting, while neither the lead nor its owner has said anything yet.
struct LeadGreeting: View {
  let store: InternStore
  let lead: Intern
  var body: some View {
    let off = store.leadMode == .off
    let waiting = store.leadCases.count
    // The cards come first: with little room above them it says nothing.
    ViewThatFits(in: .vertical) {
      VStack(spacing: 0) {
        if off {
          InternMascotView(avatar: lead.avatar, resting: true, size: 64)
        } else {
          LiveInternFace(avatar: lead.avatar, act: .idle, size: 64)
        }
        Text(waitingLine(waiting) ?? (off ? "Lead is off" : "You're all caught up"))
          .font(.system(size: 20, weight: .semibold)).padding(.top, 16)
        if waiting == 0 {
          Text(
            off
              ? "Your chats wait for you, as usual."
              : "When a chat needs you, it shows up here."
          )
          .font(.system(size: 15)).foregroundStyle(.secondary).padding(.top, 4)
        }
      }
      .multilineTextAlignment(.center).padding(24)
      Color.clear.frame(height: 0)
    }
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .accessibilityElement(children: .combine)
  }
}

/// What the lead's chat keeps at the bottom: a card per waiting chat, then the message box. While
/// you write on a card, the keyboard takes the message box's place.
struct LeadDock<Composer: View>: View {
  let workspace: WorkspaceModel
  let files: ChatFiles
  /// The conversation above has begun, so the cards leave it room.
  let talked: Bool
  let openFile: OpenChatFile
  let openChat: (SessionRow) -> Void
  @ViewBuilder let composer: () -> Composer
  @Environment(\.chatRoom) private var room
  @State private var composerHeight: CGFloat = 56
  @State private var replying: String?
  @State private var keyboard = false

  var body: some View {
    let store = workspace.lead
    let cases = store.leadCases
    let typing = keyboard && cases.contains { $0.id == replying }
    VStack(spacing: 0) {
      if !cases.isEmpty {
        LeadDeck(
          workspace: workspace, cases: cases, typing: typing,
          tallest: typing ? room : (room - composerHeight) * (talked ? 0.78 : 1),
          openFile: openFile, openChat: openChat, replying: $replying)
      }
      if !typing {
        composer().onGeometryChange(for: CGFloat.self) {
          $0.size.height
        } action: {
          composerHeight = $0
        }
      }
    }
    .environment(\.chatFiles, files)
    .leadProblem(store, "Couldn’t do that")
    #if os(iOS)
      .onReceive(
        NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)
      ) { note in
        // A hardware keyboard shows only its slim shortcut bar, which takes no one's place.
        let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect
        keyboard = (frame?.height ?? 0) > 120
      }
      .onReceive(
        NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)
      ) { _ in
        keyboard = false
      }
    #endif
  }
}

extension View {
  fileprivate func leadProblem(_ store: InternStore, _ title: String) -> some View {
    alert(
      title,
      isPresented: Binding(
        get: { store.failure[Lead.internID] != nil },
        set: { if !$0 { store.failure.removeValue(forKey: Lead.internID) } })
    ) {
      Button("OK") {}
    } message: {
      Text(store.failure[Lead.internID] ?? "")
    }
  }
}

/// One card at a time, with the next ones peeking out behind it.
private struct LeadDeck: View {
  let workspace: WorkspaceModel
  let cases: [LeadCase]
  let typing: Bool
  let tallest: CGFloat
  let openFile: OpenChatFile
  let openChat: (SessionRow) -> Void
  @Binding var replying: String?
  @State private var height: CGFloat = 0
  @Environment(\.accessibilityReduceMotion) private var reduceMotion

  var body: some View {
    let index = cases.firstIndex { $0.id == workspace.lead.leadPicked } ?? 0
    let card = cases[index]
    let behind = min(2, cases.count - 1)
    ScrollView {
      ZStack(alignment: .top) {
        ForEach(Array((0..<behind).reversed()), id: \.self) { depth in
          let shape = RoundedRectangle(cornerRadius: 22, style: .continuous)
          shape.fill(AppTheme.card.opacity(depth == 0 ? 0.7 : 0.45))
            .background(AppTheme.surface, in: shape)
            .overlay { shape.strokeBorder(AppTheme.hairline, lineWidth: 0.5) }
            .frame(height: 60)
            .padding(.horizontal, 18 * CGFloat(depth + 1))
            .padding(.top, 9 * CGFloat(behind - depth - 1))
        }
        LeadCard(
          workspace: workspace, card: card, typing: typing, tallest: tallest,
          pages: cases.count > 1 ? (index: index, count: cases.count) : nil,
          step: { by in
            workspace.lead.leadPicked = cases[(index + by + cases.count) % cases.count].id
          },
          openFile: openFile, openChat: openChat
        ) { focused in
          if focused {
            workspace.lead.leadPicked = card.id
            replying = card.id
          } else if replying == card.id {
            replying = nil
          }
        }
        .id(card.id)
        .transition(
          reduceMotion
            ? .opacity
            : .asymmetric(
              insertion: .opacity.combined(with: .scale(scale: 0.965))
                .combined(with: .offset(y: -12)),
              removal: .opacity.animation(.easeOut(duration: 0.09)))
        )
        .padding(.top, 9 * CGFloat(behind))
      }
      .animation(.easeOut(duration: 0.26), value: card.id)
      .padding(.horizontal, 12).padding(.top, 8).padding(.bottom, typing ? 10 : 4)
      .onGeometryChange(for: CGFloat.self) {
        $0.size.height
      } action: {
        height = $0
      }
    }
    .scrollBounceBehavior(.basedOnSize).scrollIndicators(.hidden)
    .scrollClipDisabled(height <= tallest)
    .frame(height: height > 0 ? min(height, max(120, tallest)) : nil)
    .frame(maxWidth: 720).frame(maxWidth: .infinity)
  }
}

/// A stopped chat: what its agent needs, what it made, and the reply, which can be changed before
/// it goes.
private struct LeadCard: View {
  let workspace: WorkspaceModel
  let card: LeadCase
  let typing: Bool
  let tallest: CGFloat
  let pages: (index: Int, count: Int)?
  let step: (Int) -> Void
  let openFile: OpenChatFile
  let openChat: (SessionRow) -> Void
  let onFocus: (Bool) -> Void
  /// The picture on top. With versions to choose from, the reply picks that one.
  @State private var shown = 0
  @FocusState private var focused: Bool
  @Environment(\.colorScheme) private var scheme

  /// What a card with pictures takes beside them.
  private static let words: CGFloat = 326

  private var store: InternStore { workspace.lead }
  private var suggestion: String { card.suggestion(shown) }
  private var text: Binding<String> {
    Binding(
      get: { store.leadDrafts[card.id] ?? "" }, set: { store.leadDrafts[card.id] = $0 })
  }

  var body: some View {
    let shape = RoundedRectangle(cornerRadius: 24, style: .continuous)
    let written = text.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines)
    let reply = written.isEmpty ? suggestion : written
    VStack(alignment: .leading, spacing: 0) {
      header
      if !card.images.isEmpty {
        LeadPictures(
          images: card.images, shown: shown,
          tallest: typing ? 96 : min(440, max(130, tallest - Self.words)), named: !typing,
          pick: { next in
            // The reply that picks the old one goes with it; the owner's own words stay.
            if text.wrappedValue == suggestion { text.wrappedValue = "" }
            shown = next
          }, open: openFile
        )
        .padding(.top, 14)
      }
      Text(card.ask).font(.system(size: 16)).lineSpacing(3)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.top, 12).padding(.bottom, 14)
      bubble.padding(.leading, 34).frame(maxWidth: .infinity, alignment: .trailing)
      HStack(spacing: 2) {
        if text.wrappedValue.isEmpty && !suggestion.isEmpty {
          Button("Edit this reply", action: edit)
            .font(.system(size: 13)).foregroundStyle(.secondary).buttonStyle(.plain)
            .frame(minHeight: 44).contentShape(Rectangle())
        }
        Spacer(minLength: 8)
        LeadButton(title: "Skip", edge: .leading) {
          focused = false
          store.skip(card)
        }
        LeadButton(title: "Send", symbol: "arrow.up", edge: .trailing, prominent: true) {
          focused = false
          store.answer(card, reply)
        }
        .disabled(reply.isEmpty)
        .keyboardShortcut(focused ? KeyboardShortcut(.return, modifiers: .command) : nil)
        .accessibilityIdentifier("lead-send")
      }
      .disabled(!workspace.leadReachable)
      .padding(.top, 10)
    }
    .padding(16)
    .background(AppTheme.card, in: shape)
    .overlay { shape.strokeBorder(AppTheme.hairline, lineWidth: 0.5) }
    .shadow(color: .black.opacity(scheme == .dark ? 0 : 0.09), radius: 12, y: 4)
    .onChange(of: focused) { _, focused in onFocus(focused) }
    .accessibilityElement(children: .contain)
    .accessibilityIdentifier("lead-card")
  }

  private var header: some View {
    let chat = store.chats[card.chatId]
    let project = workspace.listedProjects.first { $0.id == chat?.spaceId }?.name
    let age = CompactTime.label(milliseconds: card.stoppedAt)
    let stopped = age == "now" ? "stopped just now" : "stopped \(age) ago"
    return HStack(spacing: 8) {
      Button {
        openChat(
          store.session(
            for: card.chatId, fallbackTitle: card.title, known: workspace.listedSessions))
      } label: {
        HStack(spacing: 10) {
          ProviderMark(providerID: chat?.harness ?? "", model: chat?.model, size: 18)
            .frame(width: 34, height: 34)
            .background(
              Color.primary.opacity(0.07),
              in: RoundedRectangle(cornerRadius: 11, style: .continuous))
          VStack(alignment: .leading, spacing: 1) {
            Text(card.title).font(.system(size: 15, weight: .medium)).foregroundStyle(.primary)
              .allowsTightening(true)
            Text([project, stopped].compactMap { $0 }.joined(separator: " · "))
              .font(.system(size: 13)).foregroundStyle(.secondary)
          }
          .lineLimit(1)
          Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
      }
      .buttonStyle(.plain).accessibilityHint("Opens this chat")
      if let pages {
        Text("\(pages.index + 1) of \(pages.count)").font(.system(size: 12)).monospacedDigit()
          .foregroundStyle(.secondary).fixedSize()
        HStack(spacing: 2) {
          turn("chevron.left", "Previous chat", .leading, -1)
          turn("chevron.right", "Next chat", .trailing, 1)
        }
      }
    }
  }

  private func turn(_ symbol: String, _ label: String, _ edge: HorizontalEdge, _ by: Int)
    -> some View
  {
    Button {
      step(by)
    } label: {
      Image(systemName: symbol).font(.system(size: 12, weight: .semibold))
        .foregroundStyle(.primary.opacity(0.85)).frame(width: 32, height: 34)
        .background(Color.primary.opacity(0.08), in: LeadButton.shape(edge))
        .contentShape(Rectangle())
    }
    .buttonStyle(.plain).accessibilityLabel(label)
  }

  /// Your reply as it will look in the chat, grey until you make it yours.
  private var bubble: some View {
    let hint = suggestion.isEmpty ? "What do you think?" : suggestion
    let written = text.wrappedValue
    let font = Font.system(size: 16)
    // The words give the field its size: on its own it takes every point there is.
    return Text(written.isEmpty ? hint : written + " ").font(font).lineLimit(6)
      .padding(.trailing, 3).opacity(0).accessibilityHidden(true)
      .overlay(alignment: .topLeading) {
        TextField(
          "", text: text,
          prompt: Text(hint).foregroundStyle(AppTheme.surface.opacity(0.62)), axis: .vertical
        )
        .font(font).lineLimit(1...6).textFieldStyle(.plain)
        .foregroundStyle(AppTheme.surface).tint(AppTheme.surface)
        .focused($focused)
        .onKeyPress(.tab) {
          guard written.isEmpty, !suggestion.isEmpty else { return .ignored }
          text.wrappedValue = suggestion
          return .handled
        }
        .accessibilityLabel("Your reply to \(card.title)")
        .accessibilityIdentifier("lead-reply")
      }
      .padding(.horizontal, 15).padding(.vertical, 10)
      .background(
        Color.primary,
        in: UnevenRoundedRectangle(
          topLeadingRadius: 18, bottomLeadingRadius: 18, bottomTrailingRadius: 6,
          topTrailingRadius: 18, style: .continuous)
      )
      .contentShape(Rectangle())
      .onTapGesture { focused = true }
  }

  private func edit() {
    text.wrappedValue = suggestion
    focused = true
  }
}

/// Half of a pair of buttons that sit against each other.
private struct LeadButton: View {
  let title: String
  var symbol: String?
  let edge: HorizontalEdge
  var prominent = false
  let action: () -> Void
  @Environment(\.isEnabled) private var enabled

  static func shape(_ edge: HorizontalEdge) -> UnevenRoundedRectangle {
    let (left, right): (CGFloat, CGFloat) = edge == .leading ? (22, 6) : (6, 22)
    return UnevenRoundedRectangle(
      topLeadingRadius: left, bottomLeadingRadius: left, bottomTrailingRadius: right,
      topTrailingRadius: right, style: .continuous)
  }

  var body: some View {
    Button(action: action) {
      HStack(spacing: 7) {
        if let symbol { Image(systemName: symbol).font(.system(size: 13, weight: .bold)) }
        Text(title).font(.system(size: 15, weight: .semibold))
      }
      .foregroundStyle(prominent ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
      .padding(.horizontal, 20).frame(height: 44)
      .background(
        prominent ? AppTheme.userBubble : Color.primary.opacity(0.09), in: Self.shape(edge)
      )
      .opacity(enabled ? 1 : 0.45).contentShape(Rectangle())
    }
    .buttonStyle(.plain)
  }
}

/// What the chat's agent made: a pile with one on top and its neighbours peeking out at the
/// sides. A swipe brings the next one up, and a tap opens the top one.
private struct LeadPictures: View {
  let images: [LeadImage]
  let shown: Int
  let tallest: CGFloat
  /// Their names under the pile, to pick one by.
  let named: Bool
  let pick: (Int) -> Void
  let open: OpenChatFile
  @State private var width: CGFloat = 0
  @State private var drag: CGFloat = 0

  /// Steps from the top one, going round, so both sides have a neighbour.
  private func away(_ index: Int) -> Int {
    let half = (images.count - 1) / 2
    let steps = (index - shown + half) % images.count
    return (steps < 0 ? steps + images.count : steps) - half
  }

  var body: some View {
    VStack(spacing: 8) {
      ZStack {
        ForEach(Array(images.enumerated()), id: \.element.id) { index, image in
          let steps = away(index)
          LeadPicture(
            image: image, front: steps == 0,
            widest: images.count > 1 ? width * 0.85 : width, tallest: tallest,
            side: CGFloat(min(1, max(-1, steps))), drag: steps == 0 ? drag : 0
          ) {
            if steps == 0 {
              open(ChatFilePreviewTarget(path: image.path, attachment: true), image.name)
            } else {
              move(to: index)
            }
          }
          .opacity(abs(steps) > 1 ? 0 : 1).zIndex(steps == 0 ? 1 : 0)
        }
      }
      .frame(maxWidth: .infinity)
      .onGeometryChange(for: CGFloat.self) {
        $0.size.width
      } action: {
        width = $0
      }
      .contentShape(Rectangle())
      .modifier(
        PictureSwipe(enabled: images.count > 1, changed: { drag = $0 }, ended: settle))
      if images.count > 1 && named {
        ViewThatFits(in: .horizontal) {
          names
          ScrollView(.horizontal) { names }.scrollIndicators(.hidden)
        }
      }
    }
  }

  private var names: some View {
    HStack(spacing: 2) {
      ForEach(Array(images.enumerated()), id: \.element.id) { index, image in
        let on = index == shown
        Button {
          move(to: index)
        } label: {
          Text(image.name).font(.system(size: 13)).lineLimit(1)
            .foregroundStyle(on ? .primary : .secondary)
            .padding(.horizontal, 13).frame(height: 32)
            .background(Color.primary.opacity(on ? 0.09 : 0), in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain).accessibilityAddTraits(on ? .isSelected : [])
      }
    }
  }

  /// Lets go of the top one, which was heading for `reach`.
  private func settle(_ reach: CGFloat) {
    if abs(reach) > 60 {
      move(to: (shown + (reach < 0 ? 1 : -1) + images.count) % images.count)
    } else {
      withAnimation(.snappy(duration: 0.26)) { drag = 0 }
    }
  }

  private func move(to index: Int) {
    withAnimation(.snappy(duration: 0.3)) {
      drag = 0
      pick(index)
    }
  }
}

/// Swiping through a pile. It is the swipe's alone: the picture under it isn't pressed, and the
/// chat doesn't turn to its next page.
private struct PictureSwipe: ViewModifier {
  let enabled: Bool
  let changed: (CGFloat) -> Void
  /// Where it was heading when it was let go.
  let ended: (CGFloat) -> Void
  func body(content: Content) -> some View {
    #if os(iOS)
      content.gesture(
        AxisPan(
          axis: .horizontal, enabled: enabled, changed: changed,
          ended: { ended($0 + $1 * 0.15) }))
    #else
      content.highPriorityGesture(
        DragGesture(minimumDistance: 14)
          .onChanged { changed($0.translation.width) }
          .onEnded { ended($0.predictedEndTranslation.width) },
        including: enabled ? .all : .subviews)
    #endif
  }
}

private struct LeadPicture: View {
  let image: LeadImage
  let front: Bool
  let widest: CGFloat
  let tallest: CGFloat
  /// Where it peeks out: -1 on the left, 1 on the right, 0 on top.
  let side: CGFloat
  let drag: CGFloat
  let tap: () -> Void
  @Environment(\.chatFiles) private var files
  @Environment(\.colorScheme) private var scheme
  @State private var picture: NativeImage?
  @State private var problem: String?
  @State private var attempt = 0

  private struct Load: Equatable {
    let path: String
    let rpc: ObjectIdentifier?
    let attempt: Int
  }

  private var size: CGSize {
    guard let picture, picture.size.width > 0, picture.size.height > 0 else {
      return CGSize(width: min(widest, 300), height: min(tallest, 200))
    }
    let scale = min(widest / picture.size.width, tallest / picture.size.height)
    return CGSize(width: picture.size.width * scale, height: picture.size.height * scale)
  }

  var body: some View {
    let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
    let size = size
    Button {
      if front && picture == nil && problem != nil { attempt += 1 } else { tap() }
    } label: {
      ZStack {
        shape.fill(AppTheme.bubble)
        if let picture {
          Image(nativeImage: picture).resizable().scaledToFit()
        } else if problem == nil {
          ProgressView().controlSize(.small)
        } else {
          Text("This picture couldn't be loaded. Try again").font(.system(size: 13))
            .foregroundStyle(.secondary).multilineTextAlignment(.center).padding(20)
        }
        // The ones behind step back into the shade.
        Color.black.opacity(front ? 0 : scheme == .dark ? 0.42 : 0.14)
      }
      .frame(width: max(0, size.width), height: max(0, size.height))
      .clipShape(shape)
      .overlay { shape.strokeBorder(AppTheme.hairline, lineWidth: 0.5) }
      .contentShape(shape)
    }
    .buttonStyle(.plain)
    .shadow(color: .black.opacity(front ? 0.22 : 0.08), radius: front ? 8 : 3, y: 2)
    .scaleEffect(1 - 0.1 * abs(side))
    .offset(x: side * size.width * 0.12 + drag)
    .accessibilityLabel(front ? "Open \(image.name)" : "Show \(image.name)")
    .task(
      id: Load(path: image.path, rpc: files?.rpc.map(ObjectIdentifier.init), attempt: attempt)
    ) {
      picture = ChatPicture.kept(image.path, attached: true, files: files)
      guard picture == nil else { return }
      problem = nil
      do {
        picture = try await ChatPicture.read(image.path, attached: true, files: files)
      } catch {
        if !Task.isCancelled { problem = error.localizedDescription }
      }
    }
  }
}

/// Settings → Experimental: the switch for the lead.
struct ExperimentalSettingsView: View {
  @Bindable var workspace: WorkspaceModel
  /// Shows the lead's conversation in the Chats tab.
  let open: (SessionRow) -> Void
  @State private var starting = false

  var body: some View {
    let store = workspace.lead
    let on = store.leadMode.map { $0 != .off } ?? false
    let computer = workspace.leadComputer?.name ?? "your computer"
    List {
      Section {
        Toggle(
          "Lead",
          isOn: Binding(
            get: { on || starting },
            set: { next in
              if next { starting = true } else { Task { await store.setLeadMode(.off) } }
            })
        )
        .tint(AppTheme.accent)
        .disabled(!store.leadOffered || !workspace.leadReachable || store.leadChanging)
        .accessibilityIdentifier("lead-switch")
        if on {
          Button {
            openLead()
          } label: {
            MoreRow(title: "Open Lead", icon: "bubble.left")
          }
          .buttonStyle(.plain)
        }
      } header: {
        Text("Try features that are still in development.").textCase(nil)
          .font(.footnote.weight(.regular))
      } footer: {
        Text(
          !workspace.leadReachable
            ? "Connect to your computer to use Lead."
            : !store.leadOffered
              ? "Update Zuse on \(computer) to use Lead."
              : "One chat that answers your other chats on \(computer) when they stop. It runs on your own model. Turning this off stops it."
        )
      }
    }
    .settingsList()
    .navigationTitle("Experimental").compactNavigationTitle()
    .modifier(LeadProblemBehindSheet(store: store, starting: starting))
    .sheet(isPresented: $starting) {
      LeadStartSheet(workspace: workspace) {
        starting = false
        openLead()
      }
    }
  }

  private func openLead() {
    if let chat = workspace.leadChat { open(chat) }
  }
}

/// The start sheet says its own problems.
private struct LeadProblemBehindSheet: ViewModifier {
  let store: InternStore
  let starting: Bool
  func body(content: Content) -> some View {
    if starting { content } else { content.leadProblem(store, "Couldn’t change Lead") }
  }
}

/// What the lead does and how it should work, before it starts.
private struct LeadStartSheet: View {
  let workspace: WorkspaceModel
  let started: () -> Void
  @Environment(\.dismiss) private var dismiss
  @State private var mode = LeadMode.ask

  var body: some View {
    let store = workspace.lead
    NavigationStack {
      ScrollView {
        VStack(spacing: 0) {
          LiveInternFace(avatar: Lead.avatar, act: .idle, size: 84)
          Text("Never leave a chat waiting").font(.system(size: 24, weight: .semibold))
            .padding(.top, 18)
          Text("When one of your chats stops and needs an answer, Lead writes the reply you would.")
            .font(.system(size: 15)).foregroundStyle(.secondary).padding(.top, 8)
            .frame(maxWidth: 340)
          HStack(spacing: 10) {
            choice(.ask)
            choice(.auto)
          }
          .fixedSize(horizontal: false, vertical: true)
          .padding(.top, 26)
          Button {
            Task { if await store.setLeadMode(mode) != nil { started() } }
          } label: {
            Group {
              if store.leadChanging { ProgressView() } else { Text("Start") }
            }
            .frame(maxWidth: .infinity)
          }
          .brandProminentButton().controlSize(.large)
          .disabled(store.leadChanging || !workspace.leadReachable)
          .padding(.top, 16)
          .accessibilityIdentifier("lead-start")
          Text("Reads your recent replies to learn how you answer. Runs on your own model.")
            .font(.system(size: 13)).foregroundStyle(.secondary).padding(.top, 12)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 20).padding(.bottom, 20)
        .frame(maxWidth: 480).frame(maxWidth: .infinity)
      }
      .scrollBounceBehavior(.basedOnSize)
      .background(AppTheme.surface)
      .compactNavigationTitle()
      .toolbar {
        ToolbarItem(placement: .cancellationAction) {
          Button("Close", systemImage: "xmark") { dismiss() }.tint(.primary)
        }
      }
    }
    .leadProblem(store, "Couldn’t start Lead")
    .nativeSheetSize(width: 460, height: 540)
    #if os(iOS)
      .presentationDetents([.height(580), .large])
    #endif
  }

  private func choice(_ option: LeadMode) -> some View {
    let chosen = option == mode
    let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
    return Button {
      mode = option
    } label: {
      VStack(alignment: .leading, spacing: 1) {
        Image(systemName: option.symbol).font(.system(size: 18))
          .foregroundStyle(chosen ? .primary : .secondary).padding(.bottom, 11)
        Text(option.label).font(.system(size: 15, weight: .medium)).foregroundStyle(.primary)
        Text(option.note).font(.system(size: 13)).foregroundStyle(.secondary)
          .fixedSize(horizontal: false, vertical: true)
      }
      .multilineTextAlignment(.leading)
      .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
      .padding(16)
      .background(AppTheme.card, in: shape)
      .overlay {
        shape.strokeBorder(
          chosen ? Color.primary : AppTheme.hairline, lineWidth: chosen ? 1.5 : 0.5)
      }
      .contentShape(shape)
    }
    .buttonStyle(.plain).accessibilityAddTraits(chosen ? .isSelected : [])
  }
}
