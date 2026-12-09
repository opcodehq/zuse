import AVFoundation
import Speech
import SwiftUI
import ZuseCore

/// Writes down what you say at the end of a message. The phone does the listening itself: what
/// the microphone hears goes nowhere else.
@MainActor @Observable final class Dictation {
  enum Phase { case off, starting, listening, finishing }
  private(set) var phase = Phase.off
  var problem: DictationProblem?
  let meter = DictationMeter()
  var active: Bool { phase != .off }
  /// Just wrote something, to be read over before it is sent.
  var reviewing = false

  @ObservationIgnored private var text: Binding<String>?
  /// What was already written, what dictation has made of it, and what was said.
  @ObservationIgnored private var before = ""
  @ObservationIgnored private var written = ""
  @ObservationIgnored private var said = DictatedText()
  @ObservationIgnored private let microphone = Microphone()
  @ObservationIgnored private var listener: (any SpeechListener)?
  @ObservationIgnored private var task: Task<Void, Never>?
  @ObservationIgnored private var interruptions: [any NSObjectProtocol] = []

  func start(_ text: Binding<String>) {
    guard phase == .off else { return }
    phase = .starting
    problem = nil
    reviewing = false
    self.text = text
    before = text.wrappedValue
    written = before
    said = DictatedText()
    meter.clear()
    task = Task {
      var failure: Error?
      do { try await listen() } catch { failure = error }
      // Ended already, and maybe started again since.
      guard !Task.isCancelled else { return }
      end()
      if let failure {
        problem =
          failure as? DictationProblem
          ?? DictationProblem(message: "Dictation isn’t working right now. Try again in a moment.")
      }
    }
  }
  /// Stops listening; the last words heard are still written.
  func finish() {
    guard phase == .listening else {
      end()
      return
    }
    phase = .finishing
    microphone.stop()
    listener?.finish()
    let finishing = task
    Task {
      try? await Task.sleep(for: .seconds(2))
      if task == finishing, phase == .finishing { end() }
    }
  }
  /// Stops at once, with what is written so far.
  func end() {
    guard phase != .off else { return }
    phase = .off
    reviewing = written != before
    task?.cancel()
    task = nil
    microphone.stop()
    listener?.cancel()
    listener = nil
    text = nil
    for observer in interruptions { NotificationCenter.default.removeObserver(observer) }
    interruptions = []
    #if os(iOS)
      UIApplication.shared.isIdleTimerDisabled = false
    #endif
  }

  private func listen() async throws {
    #if DEBUG
      if ProcessInfo.processInfo.arguments.contains("--dictation-preview") {
        return try await rehearse()
      }
    #endif
    guard await AVAudioApplication.requestRecordPermission() else {
      throw DictationProblem(
        message: "Let Zuse use the microphone in Settings to dictate.", settings: true)
    }
    try Task.checkCancellation()
    let listener = try await Self.listener()
    guard !Task.isCancelled else {
      listener.cancel()
      return
    }
    self.listener = listener
    let (levels, level) = AsyncStream.makeStream(
      of: Float.self, bufferingPolicy: .bufferingNewest(1))
    try await microphone.start { buffer in
      listener.listen(to: buffer)
      level.yield(Microphone.level(of: buffer))
    }
    guard !Task.isCancelled else {
      // Ended while it was starting; unless listening again, the microphone goes off.
      if phase == .off { microphone.stop() }
      return
    }
    phase = .listening
    watchForInterruptions()
    #if os(iOS)
      // Talking doesn't keep the screen awake.
      UIApplication.shared.isIdleTimerDisabled = true
    #endif
    let metering = Task { for await level in levels { meter.add(level) } }
    defer { metering.cancel() }
    for try await heard in listener.heard {
      try Task.checkCancellation()
      guard write(heard) else { return }
    }
  }
  #if DEBUG
    /// `--dictation-preview`: what listening looks like, without a microphone to hear with.
    private func rehearse() async throws {
      phase = .listening
      for sentence in ["Fix the list that doesn’t refresh.", "Then run the tests and push it."] {
        let words = sentence.split(separator: " ")
        for count in 1...words.count {
          for _ in 0..<4 {
            try await Task.sleep(for: .milliseconds(70))
            meter.add(.random(in: 0.15...0.9))
          }
          let text = words.prefix(count).joined(separator: " ")
          guard write(HeardSpeech(text: text, settled: count == words.count)) else { return }
        }
      }
      while phase == .listening {
        try await Task.sleep(for: .milliseconds(70))
        meter.add(.random(in: 0...0.08))
      }
    }
  #endif
  /// False once you change the message by hand, which dictation would only undo.
  private func write(_ heard: HeardSpeech) -> Bool {
    guard let text, text.wrappedValue == written else { return false }
    said.hear(heard.text, settled: heard.settled, closing: heard.closing)
    let next = said.appended(to: before)
    guard next != written else { return true }
    written = next
    text.wrappedValue = next
    return true
  }
  /// A call or another app ends it.
  private func watchForInterruptions() {
    #if os(iOS)
      interruptions = [
        AVAudioSession.interruptionNotification, UIApplication.didEnterBackgroundNotification,
      ].map { name in
        NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) {
          [weak self] _ in
          MainActor.assumeIsolated { self?.finish() }
        }
      }
    #endif
  }
  private static func listener() async throws -> any SpeechListener {
    let locale = Locale.preferredLanguages.first.map(Locale.init(identifier:)) ?? .current
    if #available(iOS 26, macOS 26, *),
      let listener = try? await ModelListener(locale: locale)
    {
      return listener
    }
    return try await RecognizerListener(locale: locale)
  }
}

struct DictationProblem: LocalizedError {
  let message: String
  /// It is put right in Settings.
  var settings = false
  var errorDescription: String? { message }
}

// MARK: - Listening

private struct HeardSpeech: Sendable {
  let text: String
  let settled: Bool
  var closing = false
}

/// Turns sound into words. `listen` is called on the microphone's thread.
private protocol SpeechListener: Sendable {
  var heard: AsyncThrowingStream<HeardSpeech, Error> { get }
  func listen(to buffer: AVAudioPCMBuffer)
  /// No more sound is coming; `heard` ends after the last words.
  func finish()
  func cancel()
}

/// Words worth expecting from someone talking to a coding agent.
private let vocabulary = [
  "Zuse", "Zapper", "Claude", "Codex", "GitHub", "pull request", "TypeScript", "JavaScript",
  "SwiftUI", "API", "RPC", "CLI", "JSON", "SQL", "Postgres", "npm", "repo", "refactor", "localhost",
]

/// The system's own speech model.
@available(iOS 26, macOS 26, *)
private final class ModelListener: SpeechListener, @unchecked Sendable {
  let heard: AsyncThrowingStream<HeardSpeech, Error>
  private let analyzer: SpeechAnalyzer
  private let input: AsyncStream<AnalyzerInput>.Continuation
  private let format: AVAudioFormat
  /// Used only on the microphone's thread.
  private var converter: AVAudioConverter?

  init?(locale: Locale) async throws {
    guard SpeechTranscriber.isAvailable,
      let locale = await SpeechTranscriber.supportedLocale(equivalentTo: locale)
    else { return nil }
    let transcriber = SpeechTranscriber(
      locale: locale, transcriptionOptions: [],
      reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
    // The first time, the phone fetches the language.
    if let missing = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
      try await missing.downloadAndInstall()
    }
    guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber])
    else { return nil }
    self.format = format
    analyzer = SpeechAnalyzer(modules: [transcriber])
    let context = AnalysisContext()
    context.contextualStrings = [.general: vocabulary]
    try await analyzer.setContext(context)
    let (sound, input) = AsyncStream.makeStream(of: AnalyzerInput.self)
    self.input = input
    heard = AsyncThrowingStream { stream in
      let reading = Task {
        do {
          for try await result in transcriber.results {
            stream.yield(
              HeardSpeech(text: String(result.text.characters), settled: result.isFinal))
          }
          stream.finish()
        } catch { stream.finish(throwing: error) }
      }
      stream.onTermination = { _ in reading.cancel() }
    }
    try await analyzer.start(inputSequence: sound)
  }
  func listen(to buffer: AVAudioPCMBuffer) {
    if converter?.inputFormat != buffer.format {
      converter = AVAudioConverter(from: buffer.format, to: format)
      converter?.primeMethod = .none
    }
    let frames = Double(buffer.frameLength) * format.sampleRate / buffer.format.sampleRate
    guard let converter,
      let converted = AVAudioPCMBuffer(
        pcmFormat: format, frameCapacity: AVAudioFrameCount(frames.rounded(.up)) + 16)
    else { return }
    nonisolated(unsafe) var source: AVAudioPCMBuffer? = buffer
    converter.convert(to: converted, error: nil) { _, status in
      defer { source = nil }
      status.pointee = source == nil ? .noDataNow : .haveData
      return source
    }
    if converted.frameLength > 0 { input.yield(AnalyzerInput(buffer: converted)) }
  }
  func finish() {
    input.finish()
    Task { [analyzer] in try? await analyzer.finalizeAndFinishThroughEndOfInput() }
  }
  func cancel() {
    input.finish()
    Task { [analyzer] in await analyzer.cancelAndFinishNow() }
  }
}

/// The recognizer behind older keyboards' dictation.
private final class RecognizerListener: SpeechListener, @unchecked Sendable {
  let heard: AsyncThrowingStream<HeardSpeech, Error>
  private let request = SFSpeechAudioBufferRecognitionRequest()
  private let task: SFSpeechRecognitionTask

  init(locale: Locale) async throws {
    let allowed = await withCheckedContinuation { answer in
      SFSpeechRecognizer.requestAuthorization { @Sendable in answer.resume(returning: $0) }
    }
    guard allowed == .authorized else {
      throw DictationProblem(
        message: "Let Zuse use speech recognition in Settings to dictate.", settings: true)
    }
    guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.isAvailable else {
      throw DictationProblem(message: "This phone can’t dictate in your language.")
    }
    #if !targetEnvironment(simulator)
      guard recognizer.supportsOnDeviceRecognition else {
        throw DictationProblem(message: "This phone can’t dictate in your language.")
      }
      request.requiresOnDeviceRecognition = true
    #endif
    request.shouldReportPartialResults = true
    request.addsPunctuation = true
    request.taskHint = .dictation
    request.contextualStrings = vocabulary
    let (heard, stream) = AsyncThrowingStream.makeStream(of: HeardSpeech.self)
    self.heard = heard
    task = recognizer.recognitionTask(with: request) { @Sendable result, error in
      if let result {
        stream.yield(
          HeardSpeech(
            text: result.bestTranscription.formattedString,
            settled: result.speechRecognitionMetadata != nil, closing: result.isFinal))
        if result.isFinal { stream.finish() }
      }
      if let error = error as NSError? {
        // Hearing nothing, or being told to stop, is no trouble.
        let quiet =
          error.domain == "kAFAssistantErrorDomain" && [203, 216, 1110].contains(error.code)
        let stopped = error.domain == "kLSRErrorDomain" && error.code == 301
        stream.finish(throwing: quiet || stopped ? nil : error)
      }
    }
  }
  func listen(to buffer: AVAudioPCMBuffer) { request.append(buffer) }
  func finish() { request.endAudio() }
  func cancel() { task.cancel() }
}

/// The phone's microphone. Turning it on or off takes a moment, so neither happens on the main
/// thread, and each waits for the one before.
private final class Microphone: @unchecked Sendable {
  private let queue = DispatchQueue(label: "sh.zuse.native.microphone", qos: .userInitiated)
  private var engine: AVAudioEngine?
  private var changes: (any NSObjectProtocol)?

  func start(_ hear: @escaping @Sendable (AVAudioPCMBuffer) -> Void) async throws {
    try await withCheckedThrowingContinuation { (started: CheckedContinuation<Void, Error>) in
      queue.async { started.resume(with: Result { try self.turnOn(hear) }) }
    }
  }
  func stop() { queue.async { self.turnOff() } }

  private func turnOn(_ hear: @escaping @Sendable (AVAudioPCMBuffer) -> Void) throws {
    turnOff()
    #if os(iOS)
      let session = AVAudioSession.sharedInstance()
      try session.setCategory(.record, mode: .default, options: [.allowBluetoothHFP])
      try session.setActive(true, options: .notifyOthersOnDeactivation)
    #endif
    let engine = AVAudioEngine()
    self.engine = engine
    // Putting headphones on or off moves it to another microphone.
    changes = NotificationCenter.default.addObserver(
      forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
    ) { [weak self] _ in
      self?.queue.async { try? self?.run(hear) }
    }
    do { try run(hear) } catch {
      turnOff()
      throw error
    }
  }
  private func run(_ hear: @escaping @Sendable (AVAudioPCMBuffer) -> Void) throws {
    guard let engine else { return }
    engine.inputNode.removeTap(onBus: 0)
    let format = engine.inputNode.outputFormat(forBus: 0)
    guard format.sampleRate > 0, format.channelCount > 0 else {
      throw DictationProblem(message: "There’s no microphone to listen with.")
    }
    engine.inputNode.installTap(onBus: 0, bufferSize: 2048, format: format) { buffer, _ in
      hear(buffer)
    }
    engine.prepare()
    try engine.start()
  }
  private func turnOff() {
    guard let engine else { return }
    self.engine = nil
    if let changes { NotificationCenter.default.removeObserver(changes) }
    changes = nil
    engine.inputNode.removeTap(onBus: 0)
    engine.stop()
    #if os(iOS)
      // Music that stopped for it plays on.
      try? AVAudioSession.sharedInstance().setActive(
        false, options: .notifyOthersOnDeactivation)
    #endif
  }
  /// How loud it is, from 0 to 1.
  static func level(of buffer: AVAudioPCMBuffer) -> Float {
    guard let samples = buffer.floatChannelData?[0], buffer.frameLength > 0 else { return 0 }
    var sum: Float = 0
    for index in 0..<Int(buffer.frameLength) { sum += samples[index] * samples[index] }
    let decibels = 10 * log10(max(sum / Float(buffer.frameLength), 1e-7))
    return min(1, max(0, (decibels + 52) / 40))
  }
}

// MARK: - Views

/// How loud the last couple of seconds were.
@MainActor @Observable final class DictationMeter {
  static let count = 80
  private(set) var levels = [Float](repeating: 0, count: count)
  @ObservationIgnored private var peak: Float = 0
  @ObservationIgnored private var shown = ContinuousClock.now
  func clear() { levels = [Float](repeating: 0, count: Self.count) }
  func add(_ level: Float) {
    peak = max(peak, level)
    let now = ContinuousClock.now
    guard now - shown >= .milliseconds(60) else { return }
    shown = now
    levels.removeFirst()
    levels.append(peak)
    peak = 0
  }
}

/// Starts dictating into a message.
struct DictationButton: View {
  let dictation: Dictation
  @Binding var text: String
  var body: some View {
    #if os(iOS)
      Button {
        dictation.start($text)
      } label: {
        Image(systemName: "mic").font(.system(size: 18))
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }
      .buttonStyle(.plain).foregroundStyle(.secondary)
      .accessibilityLabel("Dictate").accessibilityIdentifier("dictate")
    #endif
  }
}

/// Takes the place of a composer's controls while it listens.
struct DictationBar: View {
  let dictation: Dictation
  var body: some View {
    HStack(spacing: 4) {
      if dictation.phase == .starting {
        ProgressView().controlSize(.small).padding(.leading, 12)
        Text("Getting ready…").font(.system(size: 14)).foregroundStyle(.secondary)
        Spacer(minLength: 0)
      } else {
        DictationWave(meter: dictation.meter).frame(height: 28).padding(.leading, 10)
          .opacity(dictation.phase == .listening ? 1 : 0.4)
      }
      Button {
        dictation.finish()
      } label: {
        Image(systemName: dictation.phase == .starting ? "xmark" : "checkmark")
          .font(.system(size: 14, weight: .bold)).foregroundStyle(.primary)
          .frame(width: 32, height: 32)
          .background(Color.secondary.opacity(0.16), in: Circle())
          .frame(width: 44, height: 44).contentShape(Rectangle())
      }
      .buttonStyle(.plain)
      .accessibilityLabel(dictation.phase == .starting ? "Cancel dictation" : "Stop dictating")
      .accessibilityIdentifier("dictation-stop")
    }
  }
}

private struct DictationWave: View {
  let meter: DictationMeter
  var body: some View {
    let levels = meter.levels
    Canvas { context, size in
      let step: CGFloat = 5
      let width: CGFloat = 2.5
      for (offset, level) in levels.reversed().enumerated() {
        let x = size.width - CGFloat(offset) * step - width
        guard x >= 0 else { break }
        let height = max(width, CGFloat(level) * size.height)
        let bar = CGRect(x: x, y: (size.height - height) / 2, width: width, height: height)
        // Older sound fades away.
        context.opacity = min(1, 0.2 + x / size.width)
        context.fill(Path(roundedRect: bar, cornerRadius: width / 2), with: .color(AppTheme.accent))
      }
    }
    .accessibilityHidden(true)
  }
}

extension View {
  /// Says why dictation stopped, if it did.
  func dictationProblem(_ dictation: Dictation) -> some View {
    modifier(DictationProblemAlert(dictation: dictation))
  }
}

private struct DictationProblemAlert: ViewModifier {
  @Bindable var dictation: Dictation
  @Environment(\.openURL) private var openURL
  func body(content: Content) -> some View {
    content.alert(
      "Can’t dictate",
      isPresented: Binding(
        get: { dictation.problem != nil }, set: { if !$0 { dictation.problem = nil } }),
      presenting: dictation.problem
    ) { problem in
      #if os(iOS)
        if problem.settings {
          Button("Open Settings") { openURL(URL(string: UIApplication.openSettingsURLString)!) }
        }
      #endif
      Button(problem.settings ? "Not now" : "OK", role: .cancel) {}
    } message: { problem in
      Text(problem.message)
    }
  }
}
