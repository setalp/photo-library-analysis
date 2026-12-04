import CryptoKit
import Foundation

private final class FixtureServer: @unchecked Sendable {
    enum Mode { case normal, ignoresRange, wrongRange, corrupt, disconnect, slow, unavailable }
    let lock = NSLock()
    var mode = Mode.normal
    var requests: [(String, String?)] = []
    let payloads: [String: Data] = [
        "config.json": Data("{}".utf8),
        "model.safetensors": Data((0..<65_536).map { UInt8($0 % 251) }),
    ]
    func reset(_ mode: Mode = .normal) {
        lock.lock()
        self.mode = mode
        requests = []
        lock.unlock()
    }
    func record(_ request: URLRequest) -> (Mode, Data) {
        lock.lock()
        defer { lock.unlock() }
        let name = request.url!.lastPathComponent
        requests.append((name, request.value(forHTTPHeaderField: "Range")))
        return (name == "config.json" ? .normal : mode, payloads[name]!)
    }
    func weightRange() -> String? {
        lock.lock()
        defer { lock.unlock() }
        return requests.last(where: { $0.0 == "model.safetensors" })?.1
    }
    var count: Int {
        lock.lock()
        defer { lock.unlock() }
        return requests.count
    }
}

private final class FixtureProtocol: URLProtocol, @unchecked Sendable {
    static let server = FixtureServer()
    private let stopLock = NSLock()
    private var stopped = false
    override class func canInit(with request: URLRequest) -> Bool {
        request.url?.host == "fixture.invalid"
    }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func startLoading() {
        let (mode, source) = Self.server.record(request)
        let requested = request.value(forHTTPHeaderField: "Range")
        let offset = requested.flatMap { Int($0.dropFirst(6).dropLast()) } ?? 0
        let resume = requested != nil && mode != .ignoresRange
        let start = resume ? offset : 0
        let status = mode == .unavailable ? 503 : resume ? 206 : 200
        var headers = ["Content-Length": String(source.count - start)]
        if resume {
            headers["Content-Range"] =
                "bytes \(mode == .wrongRange ? start + 1 : start)-\(source.count - 1)/\(source.count)"
        }
        let response = HTTPURLResponse(
            url: request.url!, statusCode: status, httpVersion: "HTTP/1.1", headerFields: headers)!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        DispatchQueue.global().async { [self] in
            var data = source
            if mode == .corrupt { data[0] ^= 1 }
            var at = start
            while at < data.count {
                stopLock.lock()
                let stop = stopped
                stopLock.unlock()
                if stop { return }
                let end = min(data.count, at + 4096)
                client?.urlProtocol(self, didLoad: data.subdata(in: at..<end))
                at = end
                if mode == .disconnect {
                    Thread.sleep(forTimeInterval: 0.05)
                    client?.urlProtocol(self, didFailWithError: URLError(.networkConnectionLost))
                    return
                }
                if mode == .slow { Thread.sleep(forTimeInterval: 0.03) }
            }
            client?.urlProtocolDidFinishLoading(self)
        }
    }
    override func stopLoading() {
        stopLock.lock()
        stopped = true
        stopLock.unlock()
    }
}

@main struct CheckModelSetup {
    static func manifest() throws -> ModelManifest {
        let files = FixtureProtocol.server.payloads.mapValues { data in
            [
                "bytes": data.count,
                "sha256": SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined(),
            ] as [String: Any]
        }
        return try ModelManifest(
            data: JSONSerialization.data(withJSONObject: [
                "repository": "fixture/model", "revision": String(repeating: "a", count: 40),
                "files": files,
            ]))
    }
    static func installer(_ root: URL, override: URL? = nil, reserve: Int64 = 0) throws
        -> ModelInstaller
    {
        ModelInstaller(
            manifest: try manifest(), root: root, overrideDirectory: override,
            downloadRoot: URL(string: "https://fixture.invalid/")!, reserveBytes: reserve
        ) {
            let configuration = URLSessionConfiguration.ephemeral
            configuration.protocolClasses = [FixtureProtocol.self]
            return configuration
        }
    }
    static func prepare(_ installer: ModelInstaller, download: Bool = true) async throws -> URL? {
        try await installer.prepare(download: download) { _ in }
    }
    static func partial(_ installer: ModelInstaller, bytes: Int, corrupt: Bool = false) throws {
        try FileManager.default.createDirectory(
            at: installer.staging, withIntermediateDirectories: true)
        try FixtureProtocol.server.payloads["config.json"]!.write(
            to: installer.staging.appendingPathComponent("config.json"))
        var data = Data(FixtureProtocol.server.payloads["model.safetensors"]!.prefix(bytes))
        if corrupt && !data.isEmpty { data[0] ^= 1 }
        try data.write(to: installer.staging.appendingPathComponent("model.safetensors.part"))
    }
    static func fails(_ body: () async throws -> Void) async -> String {
        do {
            try await body()
            preconditionFailure("Expected a setup failure")
        } catch { return error.localizedDescription }
    }

    @MainActor static func main() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(
            "atlas-model-tests-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let manager = FileManager.default
        try manager.createDirectory(at: root, withIntermediateDirectories: true)
        func scenario(_ name: String) throws -> ModelInstaller {
            try installer(root.appendingPathComponent(name))
        }

        precondition(
            AtlasHardware.issue(appleSilicon: true, memory: 16 * 1024 * 1024 * 1024, macOSMajor: 15)
                == nil)
        precondition(
            AtlasHardware.issue(appleSilicon: true, memory: 8 * 1024 * 1024 * 1024, macOSMajor: 15)
                != nil)
        precondition(
            AtlasHardware.issue(
                appleSilicon: false, memory: 32 * 1024 * 1024 * 1024, macOSMajor: 15) != nil)
        precondition(
            AtlasHardware.issue(appleSilicon: true, memory: 32 * 1024 * 1024 * 1024, macOSMajor: 14)
                != nil)

        FixtureProtocol.server.reset()
        let fresh = try scenario("fresh")
        let missing = try await prepare(fresh, download: false)
        precondition(missing == nil && FixtureProtocol.server.count == 0)
        let installed = try await prepare(fresh)
        precondition(installed == fresh.directory)
        precondition(!manager.fileExists(atPath: fresh.staging.path))
        let filenames = try manager.contentsOfDirectory(atPath: fresh.directory.path)
        precondition(
            Set(filenames) == Set(fresh.manifest.files.keys),
            "Installer metadata leaked into the model fingerprint")
        FixtureProtocol.server.reset(.unavailable)
        let offline = try await prepare(fresh)
        precondition(
            offline == fresh.directory && FixtureProtocol.server.count == 0,
            "Verified files were downloaded again")

        for mode in [FixtureServer.Mode.normal, .ignoresRange] {
            FixtureProtocol.server.reset(mode)
            let resumed = try scenario(mode == .normal ? "resume" : "range-ignored")
            try partial(resumed, bytes: 8192)
            _ = try await prepare(resumed)
            precondition(FixtureProtocol.server.weightRange() == "bytes=8192-")
            let actual = try Data(
                contentsOf: resumed.directory.appendingPathComponent("model.safetensors"))
            precondition(
                actual == FixtureProtocol.server.payloads["model.safetensors"],
                "Resuming appended incorrect bytes")
        }

        FixtureProtocol.server.reset(.wrongRange)
        let wrongRange = try scenario("wrong-range")
        try partial(wrongRange, bytes: 8192)
        let rangeError = await fails { _ = try await prepare(wrongRange) }
        precondition(rangeError.contains("range"), rangeError)
        let retained = try Data(
            contentsOf: wrongRange.staging.appendingPathComponent("model.safetensors.part"))
        precondition(retained.count == 8192, "An invalid range changed the partial file")

        FixtureProtocol.server.reset(.disconnect)
        let interrupted = try scenario("interrupted")
        _ = await fails { _ = try await prepare(interrupted) }
        let saved = try Data(
            contentsOf: interrupted.staging.appendingPathComponent("model.safetensors.part"))
        precondition(!saved.isEmpty && saved.count < 65_536)
        FixtureProtocol.server.reset()
        _ = try await prepare(interrupted)
        precondition(FixtureProtocol.server.weightRange() == "bytes=\(saved.count)-")

        FixtureProtocol.server.reset(.corrupt)
        let damaged = try scenario("damaged")
        let checksumError = await fails { _ = try await prepare(damaged) }
        precondition(checksumError.contains("integrity"))
        precondition(
            !manager.fileExists(atPath: damaged.directory.path), "Corrupt model became ready")
        FixtureProtocol.server.reset()
        _ = try await prepare(damaged)
        precondition(FixtureProtocol.server.count == 1, "Repair discarded a valid completed file")
        let corruptComplete = try scenario("corrupt-complete-part")
        try partial(corruptComplete, bytes: 65_536, corrupt: true)
        FixtureProtocol.server.reset()
        _ = try await prepare(corruptComplete)
        precondition(FixtureProtocol.server.weightRange() == nil)

        let oversized = try scenario("oversized-part")
        try partial(oversized, bytes: 65_536)
        var tooLong = FixtureProtocol.server.payloads["model.safetensors"]!
        tooLong.append(0)
        try tooLong.write(to: oversized.staging.appendingPathComponent("model.safetensors.part"))
        FixtureProtocol.server.reset()
        _ = try await prepare(oversized)
        precondition(
            FixtureProtocol.server.weightRange() == nil, "An oversized partial was resumed")

        try Data("broken".utf8).write(to: fresh.directory.appendingPathComponent("config.json"))
        let damagedReady = try await prepare(fresh, download: false)
        precondition(damagedReady == nil)
        FixtureProtocol.server.reset()
        _ = try await prepare(fresh)
        precondition(FixtureProtocol.server.count == 1, "Repair redownloaded intact weights")

        let locked = try scenario("locked")
        try manager.createDirectory(at: locked.root, withIntermediateDirectories: true)
        var held: ModelInstallLock? = try ModelInstallLock(at: locked.lockURL)
        let lockError = await fails { _ = try await prepare(locked) }
        precondition(lockError.contains("Another Library Atlas"))
        withExtendedLifetime(held) {}
        held = nil
        _ = try await prepare(locked)

        let noSpace = try installer(
            root.appendingPathComponent("disk-full"), reserve: Int64.max / 2)
        FixtureProtocol.server.reset()
        let spaceError = await fails { _ = try await prepare(noSpace) }
        precondition(spaceError.contains("Free at least") && FixtureProtocol.server.count == 0)

        let override = try installer(
            root.appendingPathComponent("unused"), override: fresh.directory)
        let reused = try await prepare(override, download: false)
        precondition(reused == fresh.directory && !manager.fileExists(atPath: override.root.path))
        try Data("bad".utf8).write(to: fresh.directory.appendingPathComponent("config.json"))
        let overrideError = await fails { _ = try await prepare(override) }
        precondition(
            overrideError.contains("ATLAS_MODEL_DIR"), "Override bypassed model verification")

        let extra = try scenario("extra-file")
        _ = try await prepare(extra)
        try Data("{}".utf8).write(to: extra.directory.appendingPathComponent("receipt.json"))
        let extraError = await fails { _ = try await prepare(extra, download: false) }
        precondition(
            extraError.contains("unrecognized"),
            "An extra runtime input changed the model fingerprint")
        let extraOverride = try installer(
            root.appendingPathComponent("extra-override"), override: extra.directory)
        let extraOverrideError = await fails {
            _ = try await prepare(extraOverride, download: false)
        }
        precondition(extraOverrideError.contains("unrecognized"))
        let linked = try scenario("linked-stage")
        try manager.createDirectory(at: linked.root, withIntermediateDirectories: true)
        let linkTarget = root.appendingPathComponent("link-target")
        try manager.createDirectory(at: linkTarget, withIntermediateDirectories: true)
        try manager.createSymbolicLink(at: linked.staging, withDestinationURL: linkTarget)
        let linkError = await fails { _ = try await prepare(linked) }
        precondition(linkError.contains("ordinary directory"))
        let linkContents = try manager.contentsOfDirectory(atPath: linkTarget.path)
        precondition(linkContents.isEmpty)

        FixtureProtocol.server.reset(.slow)
        let pausedInstaller = try scenario("paused")
        let setup = ModelSetup(installer: pausedInstaller, requirementError: nil)
        setup.download()
        let deadline = Date().addingTimeInterval(5)
        while FixtureProtocol.server.weightRange() == nil && FixtureProtocol.server.count < 2 {
            precondition(Date() < deadline)
            try await Task.sleep(for: .milliseconds(10))
        }
        try await Task.sleep(for: .milliseconds(70))
        setup.pause()
        await setup.wait()
        precondition(setup.state == .paused && setup.directory == nil && !setup.busy)
        precondition(!manager.fileExists(atPath: pausedInstaller.directory.path))
        FixtureProtocol.server.reset()
        var readyCalls = 0
        setup.onReady = { _ in readyCalls += 1 }
        setup.download()
        await setup.wait()
        precondition(
            setup.state == .ready && setup.directory == pausedInstaller.directory && readyCalls == 1
        )
        precondition(FixtureProtocol.server.weightRange() != nil, "Pause discarded partial bytes")

        FixtureProtocol.server.reset()
        let unsupported = ModelSetup(
            installer: try scenario("unsupported"), requirementError: "Unsupported hardware")
        unsupported.download()
        await unsupported.wait()
        precondition(
            unsupported.state == .failed("Unsupported hardware")
                && FixtureProtocol.server.count == 0)
        precondition(!manager.fileExists(atPath: unsupported.installer!.root.path))
        print(
            "Model setup checks passed: offline reuse, streamed range resume, ignored/invalid ranges, interruption, checksums, repair, locking, disk space, overrides, pause/restart and hardware gates."
        )
    }
}
