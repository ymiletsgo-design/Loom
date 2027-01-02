#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import HostInput
import PlatformServices

final class HostSpeech: PlatformSpeech {
    var isSupported: Bool { !supportedLocales.isEmpty }
    var supportedLocales: [String] { HostText.read(loom_speech_locales)?.split(separator: "\n").map(String.init) ?? [] }

    func requestAuthorization(_ completion: @escaping (Bool) -> Void) { completion(isSupported) }
    func isAvailable(locale: String, requiresOnDevice: Bool) -> Bool { loom_speech_supports(locale) }
    func makeRecognizer(locale: String, requiresOnDevice: Bool, punctuates: @escaping () -> Bool, completion: @escaping (PlatformSpeechRecognizer?) -> Void) {
        completion(loom_speech_supports(locale) ? HostSpeechRecognizer(locale) : nil)
    }
}

final class HostSpeechRecognizer: PlatformSpeechRecognizer {
    private let locale: String

    init(_ locale: String) { self.locale = locale }

    func makeTask(sampleRate: Double) -> PlatformSpeechTask { HostSpeechTask(loom_speech_open(locale, sampleRate)) }
}

private final class HostSpeechTask: PlatformSpeechTask {
    private static let events = HostReplies<(LoomSpeechEvent, String)>()
    let audioLimit: TimeInterval? = nil
    private let id: UInt32
    private var reply: UInt32 = 0

    init(_ id: UInt32) { self.id = id }

    deinit { cancel() }

    func start(_ handler: @escaping (PlatformSpeechEvent) -> Void) {
        guard reply == 0 else { return }
        reply = Self.events.add { event, text in
            handler(event == .partial || event == .phrase ? .transcript(text, confidence: nil, isFinal: event == .phrase) : .ended(event == .stopped ? .stopped : .failed))
        }
        let started = loom_speech_start(id, reply) { reply, event, text in
            let said = (event, String(cString: text))
            WindowsPlatform.onMain { event == .partial || event == .phrase ? HostSpeechTask.events.send(reply, said) : HostSpeechTask.events.answer(reply, said) }
        }
        if !started { Self.events.remove(reply) }
    }

    func append(_ samples: [Float]) { loom_speech_samples(id, samples, samples.count) }
    func endAudio() { loom_speech_finish(id) }
    func cancel() {
        loom_speech_close(id)
        Self.events.remove(reply)
    }
}
#endif
