import Foundation

extension AtlasModel {
    func call(_ args: [String]) async throws -> Data {
        guard let workspace else { throw NSError(domain: "Atlas", code: 1) }
        let pilot = args.first == "run-pilot"
        return try await client.call(workspace: workspace, arguments: args) { line in
            guard
                let row = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any]
            else { return }
            if pilot {
                guard let activity = row["stage"] as? String else { return }
                if activity.hasPrefix("Preparing ") {
                    Task { @MainActor in await self.refreshPipelineStatus() }
                } else if let count = row["completed"] as? Int,
                    let total = row["total"] as? Int, total > 0
                {
                    Task { @MainActor in
                        self.updatePilotProgress(activity, fraction: Double(count) / Double(total))
                    }
                }
                return
            }
        }
    }
}
