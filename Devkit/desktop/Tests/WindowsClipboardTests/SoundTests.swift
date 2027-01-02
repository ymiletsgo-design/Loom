#if os(Windows) && LOOM_PLATFORM_SERVICES
import Foundation
import PlatformServices
import PlatformWindows
import XCTest
@testable import WindowsClipboard

final class SoundTests: XCTestCase {
    private let folder = FileManager.default.temporaryDirectory.appendingPathComponent("loom-sounds-\(UUID().uuidString)")

    override func setUpWithError() throws { try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true) }
    override func tearDownWithError() throws { try FileManager.default.removeItem(at: folder) }

    func testThePlatformPlaysAndStopsASound() throws {
        let saved = Platform.current
        defer { Platform.install(saved) }
        WindowsPlatform.install()
        XCTAssertTrue(Platform.current.sounds.isAudible(.system))
        let file = folder.appendingPathComponent("Звук.wav")
        try silence.write(to: file)
        let sound = try XCTUnwrap(Platform.current.sounds.sound(contentsOf: file, byReference: false))
        try FileManager.default.removeItem(at: file)
        sound.volume = 0
        XCTAssertFalse(sound.stop())
        XCTAssertTrue(sound.play())
        XCTAssertTrue(sound.play())
        XCTAssertTrue(sound.stop())
        XCTAssertFalse(sound.stop())
    }

    func testRepeatingSoundsNeedAFileWithData() throws {
        let file = folder.appendingPathComponent("ring.wav"), sounds = HostSounds()
        XCTAssertNil(sounds.makeRepeatingSound(fileURL: file, repeats: -1))
        try Data().write(to: file)
        XCTAssertNil(sounds.makeRepeatingSound(fileURL: file, repeats: -1))
        try silence.write(to: file)
        for repeats in [Int.min, -1, 3, .max] {
            let sound = try XCTUnwrap(sounds.makeRepeatingSound(fileURL: file, repeats: repeats))
            sound.volume = 0
            XCTAssertTrue(sound.play())
            XCTAssertTrue(sound.stop())
            XCTAssertFalse(sound.stop())
        }
    }

    private var silence: Data {
        var wave = Data("RIFF".utf8) + [68, 1, 0, 0] + Data("WAVEfmt ".utf8) + [16, 0, 0, 0, 1, 0, 1, 0, 0xC0, 0x5D, 0, 0, 0x80, 0xBB, 0, 0, 2, 0, 16, 0]
        wave += Data("data".utf8) + [32, 1, 0, 0] + Data(count: 288)
        return wave
    }
}
#endif
