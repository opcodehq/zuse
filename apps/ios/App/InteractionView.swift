import SwiftUI
import Textual
import ZuseCore

struct InteractionView: View {
  let interaction: JSONValue
  let workspace: WorkspaceModel
  /// The plan's sheet is open.
  @State private var expanded = false
  /// The question on show, of the several one request can hold.
  @State private var page = 0
  @State private var questionHeight: CGFloat = 0
  /// The answer went out on this connection; the card leaves once the agent has it.
  @State private var sent = false
  @State private var selected: [Int: Set<Int>] = [:]
  @State private var other: [Int: String] = [:]
  @State private var feedback = ""
  @State private var submitting = false
  @State private var error: String?
  @State private var savedResponse: InteractionResponse?
  @State private var restoring = true
  private var responseMethod: String {
    kind == "Plan" ? "session.plan.respond" : "session.answerQuestion"
  }
  private var kind: String { interaction["_tag"].string ?? "" }
  private var id: String { interaction["id"].string ?? "" }
  private var expired: Bool { interaction["recoveryState"].string != nil }
  var body: some View {
    if kind == "Question" {
      questionCard.task(id: id) { await restoreResponse() }
        // A new connection brings the chat's history. A question still open in it can be answered
        // again: should the first answer arrive after all, the computer ignores the second.
        .onChange(of: workspace.connectionState) { _, state in
          if state == "Connected" { sent = false }
        }
    } else {
      planReview
    }
  }

  // MARK: Question

  /// What the agent asks, in the chat where it asked it. Several questions come one at a time.
  private var questionCard: some View {
    let shape = RoundedRectangle(cornerRadius: 22, style: .continuous)
    let questions = interaction["questions"].array
    return VStack(alignment: .leading, spacing: 12) {
      if questions.indices.contains(page) {
        ScrollView {
          questionPage(questions[page], at: page, of: questions.count)
            .onGeometryChange(for: CGFloat.self) {
              $0.size.height
            } action: {
              questionHeight = $0
            }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(maxHeight: min(questionHeight, 330))
        .disabled(locked)
        ownAnswer(questions[page], at: page).disabled(locked)
      }
      outcome
      if savedResponse == nil { questionActions(count: questions.count) }
    }
    .padding(16)
    .background(AppTheme.card, in: shape)
    .overlay { shape.strokeBorder(AppTheme.hairline, lineWidth: 1) }
    .frame(maxWidth: 720).padding(.horizontal, 12).padding(.bottom, 6)
    // Short of room, as with the keyboard up, the conversation gives way first.
    .layoutPriority(1)
    .accessibilityElement(children: .contain)
    .accessibilityIdentifier("agent-question")
  }
  private func questionPage(_ question: JSONValue, at index: Int, of count: Int) -> some View {
    VStack(alignment: .leading, spacing: 12) {
      if count > 1 {
        Text("\(index + 1) of \(count)").font(.footnote).foregroundStyle(.secondary)
      }
      Text(question["question"].string ?? "Question").font(.body.weight(.semibold))
        .fixedSize(horizontal: false, vertical: true)
      VStack(spacing: 6) {
        ForEach(Array(question["options"].array.enumerated()), id: \.offset) { option, label in
          optionRow(
            label.string ?? "", picked: selected[index, default: []].contains(option)
          ) {
            pick(option, of: index, several: question["multiSelect"].bool)
          }
        }
      }
    }
    .frame(maxWidth: .infinity, alignment: .leading)
  }
  /// Stays put below the options, so typing never hides part of it.
  private func ownAnswer(_ question: JSONValue, at index: Int) -> some View {
    TextField(
      question["options"].array.isEmpty ? "Your answer" : "Or type your own answer",
      text: Binding(get: { other[index] ?? "" }, set: { other[index] = $0 }), axis: .vertical
    )
    .lineLimit(1...5).padding(.horizontal, 14).padding(.vertical, 11)
    .background(
      Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 14, style: .continuous)
    )
    .accessibilityIdentifier("question-other")
  }
  private func optionRow(_ label: String, picked: Bool, action: @escaping () -> Void) -> some View {
    let shape = RoundedRectangle(cornerRadius: 14, style: .continuous)
    return Button(action: action) {
      HStack(spacing: 10) {
        Text(label).foregroundStyle(.primary).multilineTextAlignment(.leading)
        Spacer(minLength: 8)
        Image(systemName: picked ? "checkmark.circle.fill" : "circle")
          .foregroundStyle(picked ? AnyShapeStyle(AppTheme.accent) : AnyShapeStyle(.tertiary))
      }
      .padding(.horizontal, 14).padding(.vertical, 10).frame(minHeight: 44)
      .background(
        picked ? AppTheme.accent.opacity(0.12) : Color.primary.opacity(0.05), in: shape
      )
      .contentShape(shape)
    }
    .buttonStyle(.plain)
    .accessibilityAddTraits(picked ? .isSelected : [])
  }
  private func questionActions(count: Int) -> some View {
    HStack(spacing: 14) {
      if page > 0 { Button("Back") { page -= 1 }.tint(.secondary) }
      Spacer()
      if page + 1 < count {
        Button("Next") { page += 1 }
          .buttonStyle(.borderedProminent).tint(AppTheme.accent).disabled(!answered(page))
      } else {
        Button(sent ? "Sent" : count > 1 ? "Send answers" : "Send answer") {
          submit(approve: true)
        }
        .buttonStyle(.borderedProminent).tint(AppTheme.accent).disabled(!complete)
        .accessibilityIdentifier("question-send")
      }
    }
    .disabled(expired || locked || workspace.connectionState != "Connected")
  }
  private var locked: Bool { savedResponse != nil || submitting || restoring || sent }
  private func pick(_ option: Int, of index: Int, several: Bool) {
    var values = selected[index] ?? []
    if values.contains(option) {
      values.remove(option)
    } else if several {
      values.insert(option)
    } else {
      values = [option]
    }
    selected[index] = values
  }

  // MARK: Plan

  private var planReview: some View {
    Button {
      expanded = true
    } label: {
      Label(expired ? "Response expired" : "Review plan", systemImage: "list.clipboard")
        .font(.subheadline.weight(.semibold)).padding(12).frame(maxWidth: .infinity)
    }
    .sheet(isPresented: $expanded) {
      NavigationStack {
        ScrollView {
          VStack(alignment: .leading, spacing: 20) {
            Group {
              ChatMarkdown(text: planText)
              TextField("Feedback (optional)", text: $feedback, axis: .vertical).lineLimit(2...6)
                .textFieldStyle(.roundedBorder)
            }.disabled(savedResponse != nil || submitting || restoring)
            outcome
            if restoring { ProgressView("Restoring response…") }
            if savedResponse == nil {
              HStack {
                Button("Cancel request", role: .destructive) { submit(approve: false) }
                Spacer()
                Button("Approve plan") { submit(approve: true) }.buttonStyle(.borderedProminent)
              }.disabled(
                expired || submitting || restoring || workspace.connectionState != "Connected")
            }
          }.padding(20)
        }
        .navigationTitle("Review plan").compactNavigationTitle()
        .toolbar {
          ToolbarItem(placement: .cancellationAction) { Button("Close") { expanded = false } }
        }
      }.nativeSheetSize(width: 520, height: 560)
        .task(id: id) { await restoreResponse() }
    }
  }

  // MARK: Response

  /// What became of a response: it came too late, failed, or still has to be confirmed.
  @ViewBuilder private var outcome: some View {
    if expired {
      Label(
        "The agent is no longer accepting this response.",
        systemImage: "clock.badge.exclamationmark"
      ).foregroundStyle(.secondary)
    }
    if let error { Text(error).foregroundStyle(.red) }
    if let savedResponse {
      Text(
        savedResponse.confirmed
          ? "Response sent. Waiting for the agent to continue."
          : "Delivery is unconfirmed. Retry sends the response you already chose."
      )
      .font(.caption).foregroundStyle(.secondary)
      if !savedResponse.confirmed {
        Button("Retry saved response") { submit(approve: true) }
          .buttonStyle(.borderedProminent)
          .disabled(expired || submitting || workspace.connectionState != "Connected")
      }
    }
  }
  private func restoreResponse() async {
    restoring = true
    defer { restoring = false }
    do {
      savedResponse = try await workspace.savedInteractionResponse(
        method: responseMethod, itemID: id)
      guard let savedResponse else { return }
      if kind == "Plan" {
        feedback = savedResponse.fields["feedback"]?.string ?? ""
      } else {
        selected = [:]
        other = [:]
        for answer in savedResponse.fields["answers"]?.array ?? [] {
          guard let index = answer["questionIndex"].int else { continue }
          selected[index] = Set(answer["selected"].array.compactMap(\.int))
          other[index] = answer["other"].string ?? ""
        }
      }
    } catch { self.error = error.localizedDescription }
  }
  private func answered(_ index: Int) -> Bool {
    !(selected[index] ?? []).isEmpty
      || !(other[index] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
  }
  private var complete: Bool {
    let questions = interaction["questions"].array
    return !questions.isEmpty && questions.indices.allSatisfy(answered)
  }
  private var planText: String {
    let message = workspace.transcript.messages.last {
      $0.content["itemId"].string == id && $0.kind == "tool_use"
    }
    return message?.content["input"]["plan"].string ?? message?.content["input"].pretty
      ?? "Review the plan in the conversation before approving."
  }
  private func submit(approve: Bool) {
    submitting = true
    error = nil
    Task {
      defer { submitting = false }
      do {
        // Declining a plan sends nothing you wrote unless there's feedback.
        if approve || !feedback.isEmpty || savedResponse != nil {
          try await AIConsent.shared.require()
        }
        if let savedResponse {
          try await workspace.retryInteractionResponse(savedResponse)
        } else if kind == "Plan" {
          try await workspace.respondToPlan(
            id, outcome: approve ? "approved" : "cancelled", feedback: feedback)
        } else {
          let answers: [JSONValue] = interaction["questions"].array.indices.map { index in
            // What was typed is the answer, whatever was tapped; a choose-all question has both.
            let text = (other[index] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let both = text.isEmpty || interaction["questions"].array[index]["multiSelect"].bool
            let chosen = both ? (selected[index] ?? []).sorted() : []
            var value: [String: JSONValue] = [
              "questionIndex": .number(Double(index)),
              "selected": .array(chosen.map { .number(Double($0)) }),
            ]
            if !text.isEmpty { value["other"] = .string(text) }
            return .object(value)
          }
          try await workspace.answerQuestion(id, answers: answers)
        }
        expanded = false
        sent = true
      } catch {
        self.error = error.localizedDescription
        await restoreResponse()
      }
    }
  }
}
