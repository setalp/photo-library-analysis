import Foundation

private actor RecoveryEngine: EngineCalling {
    private var responses: [String]
    private var requests: [[String]] = []
    init(_ states: [String]) { responses = states }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func recorded() -> [[String]] { requests }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        precondition(arguments.first == "prepare-publication-maps", "Retry consulted an obsolete publication status")
        requests.append(arguments)
        precondition(!responses.isEmpty, "One retry exceeded its bounded allowance")
        let state = responses.removeFirst()
        if state == "failure" { throw CocoaError(.fileReadUnknown) }
        return try JSONSerialization.data(withJSONObject: [
            "schema_version": "fixture-map-work", "publication_id": "saved-old-publication",
            "state": state, "pending": 0, "terminal": 1, "remaining_ms": 0,
            "allowance_generation": requests.count,
        ])
    }
}
@main struct CheckMapRecovery {
    static func main() async throws {
        let root = URL(fileURLWithPath: "/fictional")
        let resources = EngineResources(root: root)
        for states in [["complete"], ["pending"], ["exhausted", "complete"], ["exhausted", "exhausted"]] {
            let client = RecoveryEngine(states)
            let result = try await DossierMapCommands.retry(workspace: root, publication: "saved-old-publication", resources: resources, client: client)
            let calls = await client.recorded()
            precondition(calls.count == states.count && result.state.rawValue == states.last)
            precondition(!calls[0].contains("--new-allowance"), "Old publication state replaced the current queue's remaining budget")
            precondition(calls.allSatisfy { $0.contains("--prepare-regions") && !$0.contains("--packs") }, "Map-only preparation must preserve the frozen set before explicit regional additions")
            if calls.count == 2 { precondition(calls[1].contains("--new-allowance")) }
        }
        let failing = RecoveryEngine(["failure"])
        do {
            _ = try await DossierMapCommands.retry(workspace: root, publication: "saved-old-publication", resources: resources, client: failing)
            preconditionFailure("An engine failure was ignored")
        } catch {}
        let calls = await failing.recorded()
        precondition(calls.count == 1)
        print("Map retry: current planning precedes allowance choice, at most one extension, no old-status decision or failure loop.")
    }
}
