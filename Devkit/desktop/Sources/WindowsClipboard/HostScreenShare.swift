#if os(Windows) && LOOM_PLATFORM_SERVICES
import CLoomHost
import Foundation
import HostInput
import PlatformServices

final class HostScreenShare: PlatformListedScreenSharing {
    private static let lock = NSLock()
    private static var listed: [PlatformShareSource] = []

    func currentSources() -> (screens: [PlatformShareSource], windows: [PlatformShareSource]) {
        let listed = Self.lock.withLock {
            Self.listed = []
            loom_screen_share_list { source, title in
                let kind: PlatformShareSource.Kind = source.kind == .screen ? .screen : .window
                HostScreenShare.listed.append(PlatformShareSource(id: PlatformShareSource.identifier(kind, Int(source.number)), kind: kind, title: String(cString: title),
                                                                  pixelWidth: Int(source.width), pixelHeight: Int(source.height)))
            }
            return Self.listed
        }
        return (listed.filter { $0.kind == .screen }, listed.filter { $0.kind == .window })
    }

    func preview(of id: String, _ settings: PlatformSharePreviewSettings) -> PlatformSharePreview? {
        guard let target = PlatformShareSource.target(of: id), let surface = WindowsPlatform.makeSharePreview() else { return nil }
        let share = LoomScreenShare(window: target.kind == .window ? UInt64(bitPattern: Int64(target.number)) : 0,
                                    device: target.kind == .screen ? UInt32(clamping: target.number) : .max,
                                    width: UInt32(clamping: settings.maximumWidth), height: UInt32(clamping: settings.maximumHeight),
                                    frames_per_second: settings.framesPerSecond, cursor: settings.showsCursor)
        return PortableCameraPreview(surface) { receive in
            var started = true
            let observation = CameraFrames.observe(receive) { started = loom_screen_share_start($0, share, CameraFrames.frame, CameraFrames.finish) }
            if started { return observation }
            observation.cancel()
            return nil
        }
    }
}
#endif
