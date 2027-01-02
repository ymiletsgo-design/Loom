#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import PlatformServices
import PlatformWindows

final class HostSounds: WindowsSoundHost {
    private let media: String

    init(media: URL? = nil) { self.media = media?.path ?? "" }

    func isAudible(_ output: PlatformSoundOutput) -> Bool { output == .system || loom_sound_audible() }

    func beep() { loom_sound_beep() }

    func playSystemSound(fileURL: URL) -> Bool { makeSound(fileURL: fileURL, byReference: true)?.play() ?? false }

    func makeSound(named name: String) -> WindowsSoundPlayback? { name.isEmpty ? nil : sound(name, media) }

    func makeSound(fileURL: URL, byReference: Bool) -> WindowsSoundPlayback? { sound("", fileURL.path) }

    func makeRepeatingSound(fileURL: URL, repeats: Int) -> WindowsSoundPlayback? { sound("", fileURL.path, repeats: Int32(clamping: repeats)) }

    private func sound(_ name: String, _ place: String, repeats: Int32 = 0) -> HostSound? {
        var file = [UInt8](repeating: 0, count: loom_sound_open(name, place))
        return loom_file_picture_copy(&file, file.count) ? HostSound(Data(file), repeats: repeats) : nil
    }

    func makeSound(data: Data) -> WindowsSoundPlayback? { data.isEmpty ? nil : HostSound(data) }
}

extension HostSounds: WindowsCursorHost {
    func applyCursor(_ resource: WindowsCursorResource) {}
    func setCursorVisible(_ visible: Bool) { loom_cursor_visible(visible) }
}

final class HostSound: WindowsSoundPlayback {
    private let file: [UInt8]
    private let repeats: Int32
    private var id: UInt32 = 0
    var volume: Float = 1 {
        didSet { loom_sound_volume(id, volume) }
    }

    init(_ data: Data, repeats: Int32 = 0) {
        file = [UInt8](data)
        self.repeats = repeats
    }

    func play() -> Bool {
        loom_sound_stop(id)
        id = loom_start_sound(file, file.count, volume, repeats)
        return id != 0
    }

    func stop() -> Bool {
        defer { id = 0 }
        loom_sound_stop(id)
        return id != 0
    }
}
#endif
