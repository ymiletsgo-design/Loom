import Foundation
import LoomCompiler
import LoomCore
import LoomUI

extension Screen {
    public struct Parts {
        let document: Document
        let title: String
        let size: CGSize
        let theme: Palette
        let images: Images
        let environment: Environment
        let libraries: LoomLibraries
        let clock: Clock
        var trust = LoomTrust.app
        public var state: [String: Value] = [:]
        public var updates: [String: Value] = [:]
        public var rightToLeft = false
        public var background: String?
        public var nativeControls: Set<NodeKind> = []
        public var isFixture = false
        public var models: LoomModelAssetSource?
        public var sounds: LoomAudioAssetSource?
        public var origin: AnyObject?

        public init(document: Document, title: String, size: CGSize, theme: Palette, images: Images, environment: Environment, libraries: LoomLibraries, clock: Clock) {
            (self.document, self.title, self.size, self.theme) = (document, title, size, theme)
            (self.images, self.environment, self.libraries, self.clock) = (images, environment, libraries, clock)
        }
    }
}
