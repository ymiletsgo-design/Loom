import Foundation
import LoomCore

extension Screen {
    public func segmentFrames(of e: Element) -> [CGRect] {
        if drawsRustPage { return hostedPage?.segmentFrames(of: e) ?? [] }
        return []
    }
}
