import Foundation
@_spi(LoomDesktop) import LoomCompiler
import LoomCore
@testable import LoomDesktop
@testable import LoomRenderer
@_spi(LoomDesktop) import LoomTools

extension Screen {
    struct Fixture {
        let document: Document
        let scenario: Scenario
        let registry: LoomLibraries
        let libraries: (LoomLibraries) -> LoomLibraries
        let prepare: (LoomRustSession) -> Void
    }

    static func load(_ options: Options, prelude: Prelude) throws -> Document {
        let url = options.screen
        let path = LoomScreenBuild.sourceFile(url).path
        do {
            return try compile(url, prelude: prelude)
        } catch let error as CompileError {
            throw Failure("\(error.file ?? path):\(error.line):\(error.column): \(error.message)")
        } catch {
            throw Failure("\(path): \(error.localizedDescription)")
        }
    }

    static func compile(_ url: URL, prelude: Prelude, source text: String? = nil, registry: LoomLibraries? = nil) throws -> Document {
        let source = try text ?? String(contentsOf: url, encoding: .utf8)
        let file = LoomScreenBuild.sourceFile(url)
        let folder = file.deletingLastPathComponent()
        let root = LoomScreenBuild.moduleRoot(from: folder)
        return try LoomCompiler.compile(source, prelude: prelude.source.prepared.get(), libraries: registry ?? prelude.libraries,
                                        resources: LoomSVG.fileResolver(base: folder), modules: LoomScreenBuild.moduleFiles(root: root), sourceID: file.path)
    }

    convenience init(_ options: Options, state extra: [String: Value] = [:], fixture: Fixture? = nil) throws {
        let screenURL = options.screen
        let prelude = try Prelude.cached(options.prelude)
        let scenario = try fixture?.scenario ?? Scenario(options.mock, name: options.scenario)
        let theme = Palette(isDark: options.isDark(mockTheme: scenario.theme))
        let environment = Environment()
        environment.fallback = DefaultEnvironment(strings: scenario.strings.mapValues(\.text))
        let document = try fixture?.document ?? Self.load(options, prelude: prelude)
        let clock = Clock(), mock = LoomMockSession(recordCalls: false)
        mock.delivery = { clock.schedule($0 / 1000, $1) }
        mock.missing = { Log.note("mock call: \($0)") }
        let registry = clock.install(in: fixture?.registry ?? prelude.libraries, for: document)
        var parts = Parts(document: document, title: options.title ?? (document.title.isEmpty ? screenURL.deletingPathExtension().lastPathComponent : document.title),
                          size: options.size ?? CGSize(width: scenario.width ?? 420, height: scenario.height ?? 700), theme: theme, images: Images(), environment: environment,
                          libraries: fixture?.libraries(registry) ?? mock.libraries(registry, document: document, responses: scenario.libraries), clock: clock)
        parts.state = scenario.state.merging(extra) { $1 }
        parts.updates = scenario.update
        (parts.rightToLeft, parts.background) = (scenario.rightToLeft, options.background)
        (parts.nativeControls, parts.isFixture) = (prelude.nativeControls, fixture != nil)
        parts.models = options.models
        parts.origin = mock
        self.init(parts)
        fixture?.prepare(runtime)
    }
}
