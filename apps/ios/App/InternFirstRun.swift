import SwiftUI
import ZuseCore

/// A ready-made goal for a first Intern: a name, what it looks after and a face.
struct InternStarter: Identifiable, Hashable {
  let name: String
  let purpose: String
  let avatar: InternAvatar
  var id: String { name }

  static let all: [InternStarter] = [
    InternStarter(
      name: "Release lead",
      purpose:
        "Keep main green, land pull requests that are ready and ship a release when it’s time.",
      avatar: InternAvatar(mascot: "bolt", color: "green")),
    InternStarter(
      name: "Bug triager",
      purpose: "Sort new issues, reproduce the clear ones and fix the small ones.",
      avatar: InternAvatar(mascot: "ace", color: "coral")),
    InternStarter(
      name: "Docs gardener",
      purpose: "Keep the docs in step with the code and fix whatever drifts.",
      avatar: InternAvatar(mascot: "squire", color: "violet")),
  ]
}

/// Three faces leaning together: the picture for having no Interns yet.
struct InternTrio: View {
  var size: CGFloat = 64
  var body: some View {
    let avatars = InternStarter.all.map(\.avatar)
    HStack(spacing: -size * 0.22) {
      ForEach(Array(avatars.enumerated()), id: \.offset) { index, avatar in
        let middle = index == 1
        InternFace(avatar: avatar, size: middle ? size : size * 0.82)
          .rotationEffect(.degrees(index == 0 ? -8 : index == 2 ? 8 : 0))
          .offset(y: middle ? -size * 0.08 : 0)
          .zIndex(middle ? 1 : 0)
      }
    }
    .accessibilityHidden(true)
  }
}

/// A mascot on a soft tile of its colour, for faces that aren't a saved Intern yet.
struct InternFace: View {
  let avatar: InternAvatar
  var size: CGFloat = 40
  var body: some View {
    let (_, color) = InternMascots.resolve(avatar)
    let shape = RoundedRectangle(cornerRadius: size * 0.28, style: .continuous)
    InternMascotView(avatar: avatar, size: size * 0.72)
      .frame(width: size, height: size)
      .background {
        shape.fill(AppTheme.card)
        shape.fill(Color(hex: color.body).opacity(0.18))
      }
      .overlay { shape.strokeBorder(Color.primary.opacity(0.06), lineWidth: 0.5) }
  }
}

/// The Interns tab with nothing in it yet: what an Intern is, one clear way to make one, and
/// three ideas to start from.
struct InternFirstRun: View {
  let create: (InternStarter?) -> Void
  var body: some View {
    VStack(spacing: 0) {
      InternTrio(size: 72).padding(.bottom, 22)
      Text("Meet your first Intern").font(.title2.weight(.semibold))
        .multilineTextAlignment(.center)
      Text(
        "An Intern looks after one goal for you. It plans the work, starts threads and asks when it needs you."
      )
      .font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
      .frame(maxWidth: 320).padding(.top, 8)
      Button {
        create(nil)
      } label: {
        Label("Create an Intern", systemImage: "plus").font(.body.weight(.semibold))
          .frame(maxWidth: 280).frame(minHeight: 30)
      }
      .brandProminentButton().controlSize(.large)
      .buttonBorderShape(.capsule)
      .padding(.top, 22)
      .accessibilityIdentifier("create-first-intern")
      VStack(alignment: .leading, spacing: 8) {
        Text("Or start from an idea").font(.footnote.weight(.medium)).foregroundStyle(.secondary)
          .padding(.leading, 4)
        VStack(spacing: 0) {
          ForEach(Array(InternStarter.all.enumerated()), id: \.element.id) { index, starter in
            if index > 0 {
              Rectangle().fill(AppTheme.hairline).frame(height: 1).padding(.leading, 58)
            }
            Button {
              create(starter)
            } label: {
              StarterRow(starter: starter)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("intern-starter-\(index)")
          }
        }
        .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay {
          RoundedRectangle(cornerRadius: 16, style: .continuous)
            .strokeBorder(AppTheme.hairline, lineWidth: 1)
        }
      }
      .frame(maxWidth: 420)
      .padding(.top, 36)
    }
    .frame(maxWidth: .infinity)
    .padding(.horizontal, 20)
  }
}

private struct StarterRow: View {
  let starter: InternStarter
  var body: some View {
    HStack(spacing: 12) {
      InternFace(avatar: starter.avatar, size: 34)
      VStack(alignment: .leading, spacing: 1) {
        Text(starter.name).font(.system(size: 16, weight: .medium)).foregroundStyle(.primary)
        Text(starter.purpose).font(.system(size: 13)).foregroundStyle(.secondary).lineLimit(1)
      }
      Spacer(minLength: 6)
      Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold))
        .foregroundStyle(.tertiary)
    }
    .padding(.horizontal, 12).frame(minHeight: 60).contentShape(Rectangle())
    .accessibilityElement(children: .combine)
    .accessibilityHint("Creates an Intern from this idea")
  }
}

/// The sidebar's Interns section with none yet: a small invitation in place of the list.
struct InternSidebarInvite: View {
  let create: () -> Void
  var body: some View {
    VStack(alignment: .leading, spacing: 10) {
      InternTrio(size: 34)
      VStack(alignment: .leading, spacing: 2) {
        Text("Create your first Intern").font(.subheadline.weight(.semibold))
        Text("It looks after one goal and asks when it needs you.")
          .font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
      }
      Button(action: create) {
        Label("New Intern", systemImage: "plus").font(.subheadline.weight(.semibold))
          .frame(maxWidth: .infinity)
      }
      .brandProminentButton().controlSize(.regular)
      .buttonBorderShape(.capsule)
      .accessibilityIdentifier("sidebar-create-first-intern")
    }
    .padding(14)
    .background(AppTheme.card, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    .overlay {
      RoundedRectangle(cornerRadius: 16, style: .continuous)
        .strokeBorder(AppTheme.hairline, lineWidth: 1)
    }
  }
}

/// Quiet stand-ins for rows that are still loading: the shape of the list, gently breathing,
/// instead of a spinner.
struct LoadingRows: View {
  var count = 4
  var tile: CGFloat = 40
  var circle = false
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var dim = false
  private let titles: [CGFloat] = [150, 118, 172, 136]
  private let details: [CGFloat] = [232, 196, 248, 184]
  var body: some View {
    VStack(spacing: 20) {
      ForEach(0..<count, id: \.self) { index in
        HStack(spacing: 12) {
          if circle {
            Circle().frame(width: tile, height: tile)
          } else {
            RoundedRectangle(cornerRadius: tile * 0.27, style: .continuous)
              .frame(width: tile, height: tile)
          }
          VStack(alignment: .leading, spacing: 9) {
            Capsule().frame(width: titles[index % 4], height: 11)
            Capsule().frame(width: details[index % 4], height: 9).opacity(0.7)
          }
          Spacer(minLength: 0)
        }
      }
    }
    .foregroundStyle(Color.primary.opacity(0.07))
    .opacity(dim ? 0.55 : 1)
    .onAppear {
      guard !reduceMotion else { return }
      withAnimation(.easeInOut(duration: 1.1).repeatForever(autoreverses: true)) { dim = true }
    }
    .padding(.vertical, 8)
    .accessibilityElement()
    .accessibilityLabel("Loading")
  }
}

/// A conversation with nothing in it yet: loading, an Intern waiting for its first message, or
/// a fresh chat.
struct ChatEmptyState: View {
  let intern: Intern?
  let loading: Bool
  var body: some View {
    Group {
      if loading {
        LoadingConversation()
      } else if let intern {
        VStack(spacing: 0) {
          InternTile(intern: intern, size: 76).padding(.bottom, 18)
          Text("\(intern.config.name) is ready").font(.title3.weight(.semibold))
          if !intern.config.purpose.isEmpty {
            Text(intern.config.purpose).font(.subheadline).foregroundStyle(.secondary)
              .lineLimit(3).padding(.top, 6)
          }
          Text("Tell it what to look at first.").font(.footnote).foregroundStyle(.tertiary)
            .padding(.top, 14)
        }
        .multilineTextAlignment(.center).frame(maxWidth: 320)
      } else {
        VStack(spacing: 8) {
          Image(systemName: "bubble.left.and.text.bubble.right").font(
            .system(size: 30, weight: .light)
          )
          .foregroundStyle(.tertiary).padding(.bottom, 4)
          Text("Nothing here yet").font(.headline)
          Text("Ask anything to get started.").font(.subheadline).foregroundStyle(.secondary)
        }
      }
    }
    .padding(.horizontal, loading ? 0 : 32)
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .accessibilityElement(children: .combine)
  }
}

/// The shape of a conversation that is still loading, gently breathing above the composer. It
/// waits a moment first, so a chat that opens quickly never flashes it.
private struct LoadingConversation: View {
  @Environment(\.accessibilityReduceMotion) private var reduceMotion
  @State private var shown = false
  @State private var dim = false
  var body: some View {
    VStack(spacing: 34) {
      exchange(bubble: 212, lines: [1, 0.94, 0.62])
      exchange(bubble: 156, lines: [0.97, 1, 0.9, 0.44])
    }
    .foregroundStyle(Color.primary.opacity(0.07))
    .opacity(dim ? 0.55 : 1).opacity(shown ? 1 : 0)
    .padding(.horizontal, 20).padding(.top, 24)
    .frame(maxWidth: 720).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
    .task {
      try? await Task.sleep(for: .milliseconds(350))
      guard !Task.isCancelled else { return }
      withAnimation(.easeOut(duration: 0.3)) { shown = true }
      guard !reduceMotion else { return }
      withAnimation(.easeInOut(duration: 1.1).repeatForever(autoreverses: true)) { dim = true }
    }
    .accessibilityElement()
    .accessibilityLabel("Loading chat")
  }
  private func exchange(bubble: CGFloat, lines: [CGFloat]) -> some View {
    VStack(spacing: 24) {
      RoundedRectangle(cornerRadius: 18, style: .continuous).frame(width: bubble, height: 42)
        .frame(maxWidth: .infinity, alignment: .trailing)
      VStack(spacing: 13) {
        ForEach(lines.indices, id: \.self) { index in
          GeometryReader { geometry in
            Capsule().frame(width: geometry.size.width * lines[index])
          }
          .frame(height: 11)
        }
      }
    }
  }
}

/// A form row's title with a quiet glyph, so the rows read as settings rather than buttons.
struct FormRowLabel: View {
  let title: String
  let symbol: String
  var body: some View {
    Label {
      Text(title).foregroundStyle(.primary)
    } icon: {
      Image(systemName: symbol).foregroundStyle(.secondary)
    }
  }
}

/// Every face and colour an Intern can wear, as two rows of small swatches.
struct InternLookPicker: View {
  @Binding var avatar: InternAvatar
  var body: some View {
    let (mascot, color) = InternMascots.resolve(avatar)
    VStack(spacing: 14) {
      ScrollView(.horizontal) {
        HStack(spacing: 8) {
          ForEach(InternMascots.mascots) { option in
            let selected = option.id == mascot.id
            Button {
              withAnimation(.snappy) { avatar = InternAvatar(mascot: option.id, color: color.id) }
            } label: {
              InternMascotView(
                avatar: InternAvatar(mascot: option.id, color: color.id), size: 30
              )
              .frame(width: 46, height: 46)
              .background(
                Color(hex: color.body).opacity(selected ? 0.22 : 0.08),
                in: RoundedRectangle(cornerRadius: 13, style: .continuous)
              )
              .overlay {
                RoundedRectangle(cornerRadius: 13, style: .continuous)
                  .strokeBorder(selected ? AppTheme.accent : .clear, lineWidth: 2)
              }
            }
            .buttonStyle(.plain)
            .accessibilityLabel(option.name)
            .accessibilityAddTraits(selected ? .isSelected : [])
          }
        }
        .padding(.horizontal, 16).padding(.vertical, 2)
      }
      .scrollIndicators(.hidden)
      HStack(spacing: 12) {
        ForEach(InternMascots.colors) { option in
          let selected = option.id == color.id
          Button {
            withAnimation(.snappy) { avatar = InternAvatar(mascot: mascot.id, color: option.id) }
          } label: {
            Circle().fill(Color(hex: option.body)).frame(width: 24, height: 24)
              .padding(3)
              .overlay {
                Circle().strokeBorder(selected ? Color.primary.opacity(0.7) : .clear, lineWidth: 2)
              }
              .frame(width: 34, height: 34).contentShape(Circle())
          }
          .buttonStyle(.plain)
          .accessibilityLabel(option.id.capitalized)
          .accessibilityAddTraits(selected ? .isSelected : [])
        }
      }
    }
  }
}
