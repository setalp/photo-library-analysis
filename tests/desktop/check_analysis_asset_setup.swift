import CryptoKit
import Foundation

private actor AssetEngine: EngineCalling {
    var response: Data
    let installed: Data
    private var requests: [(URL, [String])] = []
    init(_ response: Data, installed: Data) { self.response = response; self.installed = installed }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func set(_ data: Data) { response = data }
    func recorded() -> [(URL, [String])] { requests }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        requests.append((workspace, arguments))
        switch arguments.first {
        case "analysis-assets-status": return response
        case "install-analysis-assets": response = installed; return installed
        default: preconditionFailure("Preparation unexpectedly invoked a run command")
        }
    }
}

@main struct CheckAnalysisAssetSetup {
    static func response(ready: Bool = true, animal: String = "ready_experimental", maps: String = "ready", version: String = "analysis-assets-1") throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "schema_version": version, "ready": ready,
            "animal": ["state": animal, "reason": "Fictional identity evidence; not accuracy validation", "model_id": "fixture", "generation": "fixture"],
            "maps": ["state": maps, "count": maps == "ready" ? 1 : 0,
                     "regions": [["id": "fixture", "coverage": ["west": 0, "south": 0, "east": 1, "north": 1]]]],
        ])
    }

    static func seeds(_ root: URL, animalPath: String = "Animal/manifest.json") throws {
        let body = Data("{}".utf8)
        let hash = SHA256.hash(data: body).map { String(format: "%02x", $0) }.joined()
        for folder in ["Animal", "Maps/region"] {
            let path = root.appendingPathComponent(folder)
            try FileManager.default.createDirectory(at: path, withIntermediateDirectories: true)
            try body.write(to: path.appendingPathComponent("manifest.json"))
        }
        try JSONSerialization.data(withJSONObject: [
            "schema_version": "analysis-asset-seeds-1", "animal_manifest": animalPath,
            "animal_manifest_sha256": hash, "map_packs": [["path": "Maps/region", "manifest_sha256": hash]],
        ]).write(to: root.appendingPathComponent("catalog.json"))
    }

    @MainActor static func main() async throws {
        let temporary = FileManager.default.temporaryDirectory.appendingPathComponent("atlas-assets-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: temporary) }
        let root = temporary.appendingPathComponent("Shared")
        let seedRoot = temporary.appendingPathComponent("Seeds")
        let client = AssetEngine(try response(), installed: try response())
        let setup = AnalysisAssetSetup(client: client, root: root, seeds: seedRoot)
        var readyCallbacks = 0
        setup.onReady = { readyCallbacks += 1; precondition(setup.ready) }
        await setup.prepare()
        precondition(setup.ready && readyCallbacks == 1)
        precondition(!FileManager.default.fileExists(atPath: root.path), "Checking preparation created a workspace")
        await setup.prepare()
        let checks = await client.recorded()
        precondition(checks.count == 2 && checks.allSatisfy { $0.1.first == "analysis-assets-status" },
                     "Valid installed assets were reinstalled or required bundled files")

        await client.set(try response(ready: false, animal: "missing", maps: "missing"))
        await setup.prepare()
        precondition(!setup.ready && setup.error?.contains("Reinstall") == true,
                     "Missing distribution resources silently enabled a run")
        try seeds(seedRoot)
        await setup.prepare()
        precondition(setup.ready && setup.error == nil, "Automatic preparation failed")
        var calls = await client.recorded()
        let install = calls[calls.count - 2].1
        precondition(install == ["install-analysis-assets", "--root", root.path,
                                "--animal-manifest", seedRoot.appendingPathComponent("Animal/manifest.json").path,
                                "--map-pack", seedRoot.appendingPathComponent("Maps/region").path])
        precondition(!install.contains("--experimental") && !install.contains("--animal-policy"))

        await client.set(try response(ready: false, maps: "missing"))
        await setup.prepare()
        calls = await client.recorded()
        precondition(!calls[calls.count - 2].1.contains("--animal-manifest"), "Map repair replaced a valid animal selection")
        precondition(setup.ready)

        await client.set(try response(ready: false, animal: "invalid"))
        try Data("tampered".utf8).write(to: seedRoot.appendingPathComponent("Animal/manifest.json"))
        let before = await client.recorded().count
        await setup.prepare()
        precondition(!setup.ready && setup.error?.contains("verification") == true)
        let after = await client.recorded().count
        precondition(after == before + 1, "A corrupt manifest reached installation")
        try seeds(seedRoot, animalPath: "../outside.json")
        await setup.prepare()
        precondition(!setup.ready && setup.error?.contains("path") == true,
                     "A catalog path escaped its app resources")

        for (animal, maps) in [("missing", "ready"), ("invalid", "ready"), ("ready_experimental", "missing")] {
            await client.set(try response(ready: true, animal: animal, maps: maps))
            await setup.refresh()
            precondition(!setup.ready, "Incomplete providers enabled a fresh run")
        }
        await client.set(try response(version: "future-unsupported"))
        await setup.refresh()
        precondition(!setup.ready && setup.error != nil)
        await client.set(try response(animal: "ready_accepted"))
        await setup.prepare()
        precondition(setup.ready && setup.error == nil)
        precondition(!FileManager.default.fileExists(atPath: root.path))
        let queuedClient = AssetEngine(try response(), installed: try response())
        let queued = AnalysisAssetSetup(client: queuedClient, root: root)
        queued.check()
        queued.check()
        await queued.wait()
        let queuedCalls = await queuedClient.recorded()
        precondition(queued.ready && queuedCalls.count == 1, "Concurrent checks lost their preparation task")
        let cancelled = AnalysisAssetSetup(client: queuedClient, root: root)
        cancelled.onReady = { preconditionFailure("Cancelled preparation became ready") }
        cancelled.check()
        cancelled.check()
        cancelled.cancel()
        await cancelled.wait()
        precondition(!cancelled.ready && !cancelled.busy)
        print("Automatic preparation: reuse, missing-resource recovery, no run side effects, provider-specific install, manifest verification and path containment passed.")
    }
}
