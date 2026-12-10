// Opt-in packaged integration check. Uses public bundled assets in an isolated
// temporary root; never downloads or opens the user's model or library.
import Foundation

private actor CountingEngine: EngineCalling {
    let engine: EngineClient
    private var commands: [[String]] = []
    init(_ resources: EngineResources) { engine = EngineClient(resources: resources) }
    nonisolated func resetCancellation() { engine.resetCancellation() }
    nonisolated func cancel() { engine.cancel() }
    func shutdown() async { await engine.shutdown() }
    func recorded() -> [[String]] { commands }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        commands.append(arguments)
        return try await engine.call(workspace: workspace, arguments: arguments, onProgress: onProgress)
    }
}
@main struct CheckAutomaticPreparation {
    @MainActor static func main() async throws {
        precondition(CommandLine.arguments.count == 3, "Expected app path and output report path")
        let app = URL(fileURLWithPath: CommandLine.arguments[1])
        let resources = EngineResources(root: app.appendingPathComponent("Contents/Resources"))
        let temporary = FileManager.default.temporaryDirectory.appendingPathComponent("atlas-automatic-preparation-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: temporary) }
        let root = temporary.appendingPathComponent("Shared")
        let client = CountingEngine(resources)
        let setup = AnalysisAssetSetup(client: client, root: root, seeds: resources.analysisAssetSeeds)
        let start = Date()
        precondition(!FileManager.default.fileExists(atPath: root.path))
        await setup.prepare()
        precondition(setup.ready, setup.error ?? "Fresh automatic preparation failed")
        let generation = setup.status!.animal.generation!
        let manifest = root.appendingPathComponent("AnimalModels/\(generation)/manifest.json")
        let selected = root.appendingPathComponent("AnimalModels/selected.json")
        let selection = try Data(contentsOf: selected)
        let body = try JSONSerialization.jsonObject(with: Data(contentsOf: manifest)) as! [String: Any]
        let files = body["files"] as! [[String: Any]]
        let weight = files.first { ($0["path"] as! String).hasSuffix("weight.bin") }!
        let path = manifest.deletingLastPathComponent().appendingPathComponent(weight["path"] as! String)
        await setup.prepare()
        let reused = await client.recorded()
        precondition(reused.filter { $0.first == "install-analysis-assets" }.count == 1,
                     "A valid second launch reinstalled assets")
        let reusedSelection = try Data(contentsOf: selected)
        precondition(reusedSelection == selection)
        let handle = try FileHandle(forUpdating: path)
        let original = try handle.read(upToCount: 1)![0]
        try handle.seek(toOffset: 0)
        try handle.write(contentsOf: Data([original ^ 0xff]))
        try handle.synchronize()
        try handle.close()
        await setup.prepare()
        precondition(setup.ready, setup.error ?? "Automatic same-generation repair failed")
        let repairedSelection = try Data(contentsOf: selected)
        precondition(repairedSelection == selection, "Repair changed the selected generation")
        precondition(!FileManager.default.fileExists(atPath: root.appendingPathComponent("Preparation").path),
                     "Automatic preparation created a run")
        let calls = await client.recorded()
        precondition(calls.allSatisfy { ["analysis-assets-status", "install-analysis-assets"].contains($0.first ?? "") })
        let repairs = calls.filter { $0.first == "install-analysis-assets" }
        precondition(repairs.count == 2 && !repairs[1].contains("--map-pack"),
                     "Animal repair replaced valid map resources")
        await client.shutdown()
        let result: [String: Any] = [
            "passed": true, "scope": "real bundled assets; empty-root automatic installation, reuse and exact-generation repair; no inference or user library",
            "elapsed_seconds": Date().timeIntervalSince(start), "animal_generation": generation,
            "map_regions": setup.status!.maps.count, "installation_calls": repairs.count,
            "analysis_started": false, "workspace_created": false,
        ]
        try FileManager.default.removeItem(at: temporary)
        let report = try JSONSerialization.data(withJSONObject: result, options: [.prettyPrinted, .sortedKeys])
        try report.write(to: URL(fileURLWithPath: CommandLine.arguments[2]))
        print(String(decoding: report, as: UTF8.self))
    }
}
