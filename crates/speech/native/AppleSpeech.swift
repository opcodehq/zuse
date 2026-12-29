// The recognizer in macOS 26 and later, for `src/apple.rs`. Every call blocks
// until the system answers, so it never runs on the main thread of the app.
import AVFoundation
import Foundation
import Speech

private struct SpeechProblem: LocalizedError {
  let errorDescription: String?
}

/// Written before the semaphore is signalled and read after, never at once.
private final class Outcome<T>: @unchecked Sendable {
  var result: Result<T, Error>?
}

/// Runs async work from a thread that may wait for it.
private func waiting<T>(_ work: @escaping @Sendable () async throws -> T) -> Result<T, Error> {
  let outcome = Outcome<T>()
  let done = DispatchSemaphore(value: 0)
  Task.detached {
    do { outcome.result = .success(try await work()) } catch { outcome.result = .failure(error) }
    done.signal()
  }
  done.wait()
  return outcome.result!
}

// The Speech APIs used here arrived with the macOS 26 SDK. Built with an older
// one, the system simply has nothing to offer.
#if compiler(>=6.2)
  @available(macOS 26, *)
  private final class Listener: Sendable {
    let locale: Locale
    let vocabulary: [String]

    init(locale: Locale, vocabulary: [String]) {
      self.locale = locale
      self.vocabulary = vocabulary
    }

    static func transcriber(_ locale: Locale) -> SpeechTranscriber {
      SpeechTranscriber(
        locale: locale, transcriptionOptions: [], reportingOptions: [], attributeOptions: [])
    }

    /// The first time, the system fetches the language.
    func prepare() async throws {
      let transcriber = Self.transcriber(locale)
      if let missing = try await AssetInventory.assetInstallationRequest(
        supporting: [transcriber])
      {
        try await missing.downloadAndInstall()
      }
    }

    func hear(_ samples: [Float]) async throws -> String {
      let transcriber = Self.transcriber(locale)
      guard
        let spoken = AVAudioFormat(
          commonFormat: .pcmFormatFloat32, sampleRate: 16_000, channels: 1, interleaved: false),
        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]),
        let sound = AVAudioPCMBuffer(
          pcmFormat: spoken, frameCapacity: AVAudioFrameCount(max(samples.count, 1))),
        let channel = sound.floatChannelData?[0]
      else { throw SpeechProblem(errorDescription: "The recording has no usable format.") }
      for (index, sample) in samples.enumerated() { channel[index] = sample }
      sound.frameLength = AVAudioFrameCount(samples.count)

      let analyzer = SpeechAnalyzer(modules: [transcriber])
      let context = AnalysisContext()
      context.contextualStrings = [.general: vocabulary]
      try await analyzer.setContext(context)
      let words = Task {
        var text = ""
        for try await result in transcriber.results where result.isFinal {
          text += String(result.text.characters)
        }
        return text
      }
      do {
        let (input, feed) = AsyncStream.makeStream(of: AnalyzerInput.self)
        try await analyzer.start(inputSequence: input)
        feed.yield(AnalyzerInput(buffer: try Self.convert(sound, to: format)))
        feed.finish()
        try await analyzer.finalizeAndFinishThroughEndOfInput()
        return try await words.value
      } catch {
        words.cancel()
        await analyzer.cancelAndFinishNow()
        throw error
      }
    }

    private static func convert(_ sound: AVAudioPCMBuffer, to format: AVAudioFormat) throws
      -> AVAudioPCMBuffer
    {
      guard sound.format != format else { return sound }
      let frames = Double(sound.frameLength) * format.sampleRate / sound.format.sampleRate
      guard let converter = AVAudioConverter(from: sound.format, to: format),
        let converted = AVAudioPCMBuffer(
          pcmFormat: format, frameCapacity: AVAudioFrameCount(frames.rounded(.up)) + 16)
      else { throw SpeechProblem(errorDescription: "The recording can't be converted.") }
      converter.primeMethod = .none
      nonisolated(unsafe) var source: AVAudioPCMBuffer? = sound
      var problem: NSError?
      converter.convert(to: converted, error: &problem) { _, status in
        defer { source = nil }
        status.pointee = source == nil ? .endOfStream : .haveData
        return source
      }
      if let problem { throw problem }
      return converted
    }
  }
#endif

/// The language the system would listen for, or nil when it can't.
@_cdecl("zuse_speech_preferred")
public func zuseSpeechPreferred(_ installed: UnsafeMutablePointer<Bool>)
  -> UnsafeMutablePointer<CChar>?
{
  #if compiler(>=6.2)
    guard #available(macOS 26, *), SpeechTranscriber.isAvailable else { return nil }
    let wanted = Locale.preferredLanguages.first.map(Locale.init(identifier:)) ?? .current
    let found = waiting { () -> (String, Bool)? in
      guard let locale = await SpeechTranscriber.supportedLocale(equivalentTo: wanted)
      else { return nil }
      let status = await AssetInventory.status(forModules: [Listener.transcriber(locale)])
      guard status != .unsupported else { return nil }
      return (locale.identifier(.bcp47), status == .installed)
    }
    guard case .success(let answer?) = found else { return nil }
    installed.pointee = answer.1
    return strdup(answer.0)
  #else
    return nil
  #endif
}

/// Gets the language ready. `vocabulary` holds one term per line.
@_cdecl("zuse_speech_open")
public func zuseSpeechOpen(
  _ locale: UnsafePointer<CChar>, _ vocabulary: UnsafePointer<CChar>,
  _ error: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> UnsafeMutableRawPointer? {
  #if compiler(>=6.2)
    if #available(macOS 26, *) {
      let listener = Listener(
        locale: Locale(identifier: String(cString: locale)),
        vocabulary: String(cString: vocabulary).split(separator: "\n").map(String.init))
      switch waiting({ try await listener.prepare() }) {
      case .success: return Unmanaged.passRetained(listener).toOpaque()
      case .failure(let problem): error.pointee = strdup(problem.localizedDescription)
      }
    }
  #endif
  return nil
}

@_cdecl("zuse_speech_hear")
public func zuseSpeechHear(
  _ listener: UnsafeMutableRawPointer, _ samples: UnsafePointer<Float>, _ count: Int,
  _ error: UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>
) -> UnsafeMutablePointer<CChar>? {
  #if compiler(>=6.2)
    if #available(macOS 26, *) {
      let listener = Unmanaged<Listener>.fromOpaque(listener).takeUnretainedValue()
      let sound = Array(UnsafeBufferPointer(start: samples, count: count))
      switch waiting({ try await listener.hear(sound) }) {
      case .success(let text): return strdup(text)
      case .failure(let problem): error.pointee = strdup(problem.localizedDescription)
      }
    }
  #endif
  return nil
}
