import Foundation

private actor RecoveryEngine: EngineCalling {
    private var responses: [String]
    private var requests: [[String]] = []
    init(_ states: [String]) { responses = states }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func recorded() -> [[String]] { requests }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        precondition(
            arguments.first == "prepare-publication-maps",
            "Retry consulted an obsolete publication status")
        requests.append(arguments)
        precondition(!responses.isEmpty, "One retry exceeded its bounded allowance")
        let state = responses.removeFirst()
        if state == "failure" { throw CocoaError(.fileReadUnknown) }
        return try JSONSerialization.data(withJSONObject: [
            "schema_version": "fixture-map-work", "publication_id": "saved-old-publication",
            "state": state, "pending": 0, "terminal": 1, "remaining_ms": 0,
            "allowance_generation": requests.count,
            "latest_map_publication_id": "saved-new-publication",
        ])
    }
}
@main struct CheckMapRecovery {
    static func main() async throws {
        let root = URL(fileURLWithPath: "/fictional")
        let resources = EngineResources(root: root)
        for states in [
            ["complete"], ["pending"], ["exhausted", "complete"], ["exhausted", "exhausted"],
        ] {
            let client = RecoveryEngine(states)
            let result = try await DossierMapCommands.retry(
                workspace: root, publication: "saved-old-publication", resources: resources,
                client: client)
            let calls = await client.recorded()
            precondition(calls.count == states.count && result.state.rawValue == states.last)
            precondition(
                !calls[0].contains("--new-allowance"),
                "Old publication state replaced the current queue's remaining budget")
            precondition(
                calls.allSatisfy { $0.contains("--prepare-regions") && !$0.contains("--packs") },
                "Map-only preparation must preserve the frozen set before explicit regional additions"
            )
            if calls.count == 2 {
                precondition(calls[1].contains("--new-allowance"))
                // Map work replaced the report: the second attempt continues the new one.
                precondition(
                    calls[1].contains("saved-new-publication"), "Retry used a pruned report")
            }
        }
        // With the model, a place renamed by map work rewrites the profile.
        let withModel = RecoveryEngine(["complete"])
        _ = try await DossierMapCommands.retry(
            workspace: root, publication: "saved-old-publication", resources: resources,
            client: withModel, model: root.appendingPathComponent("model"))
        let modelCall = await withModel.recorded()[0]
        precondition(
            modelCall.contains("--model") && modelCall.contains("--inference-worker"),
            "Retry map must let the engine rewrite a renamed profile")
        let failing = RecoveryEngine(["failure"])
        do {
            _ = try await DossierMapCommands.retry(
                workspace: root, publication: "saved-old-publication", resources: resources,
                client: failing)
            preconditionFailure("An engine failure was ignored")
        } catch {}
        let calls = await failing.recorded()
        precondition(calls.count == 1)
        // A run holding the workspace lock makes map preparation wait.
        let workspace = FileManager.default.temporaryDirectory
            .appendingPathComponent("atlas-map-recovery-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: workspace, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: workspace) }
        precondition(
            !DossierMapCommands.workspaceBusy(workspace), "A workspace without a lock is idle")
        let lock = workspace.appendingPathComponent("atlas.lock")
        FileManager.default.createFile(atPath: lock.path, contents: nil)
        precondition(!DossierMapCommands.workspaceBusy(workspace), "An unheld lock is idle")
        let held = open(lock.path, O_RDWR)
        precondition(held >= 0 && flock(held, LOCK_EX | LOCK_NB) == 0)
        precondition(
            DossierMapCommands.workspaceBusy(workspace), "A held run lock must read as busy")
        flock(held, LOCK_UN)
        close(held)
        precondition(!DossierMapCommands.workspaceBusy(workspace), "A released lock is idle again")
        precondition(
            DossierMapCommands.isWorkspaceBusy(
                CocoaError(
                    .fileReadUnknown,
                    userInfo: [
                        NSLocalizedDescriptionKey:
                            "This workspace is busy in another Atlas process; its active job must finish or stop first"
                    ])))
        print(
            "Map retry: current planning precedes allowance choice, at most one extension, no old-status decision or failure loop."
        )
    }
}
