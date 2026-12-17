import Foundation

extension AtlasModel {
    func call(_ args: [String]) async throws -> Data {
        guard let workspace else { throw NSError(domain: "Atlas", code: 1) }
        let pilot = args.first == "run-pilot"
        return try await client.call(workspace: workspace, arguments: args) { line in
            guard
                let row = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any]
            else { return }
            guard pilot else { return }
            if row["heartbeat"] as? Bool == true,
                let seconds = row["request_elapsed_seconds"] as? Int
            {
                Task { @MainActor in
                    guard self.workspace == workspace, self.analysisActive else { return }
                    self.pilotRequestSeconds = seconds
                }
                return
            }
            guard let activity = row["stage"] as? String, let count = row["completed"] as? Int,
                let total = row["total"] as? Int
            else { return }
            let reused = row["reused"] as? Int ?? 0
            let failed = row["failed"] as? Int ?? 0
            Task { @MainActor in
                guard self.workspace == workspace, self.analysisActive else { return }
                self.pilotRequestSeconds = nil
                if activity.hasPrefix("Preparing "),
                    PipelineStage(
                        rawValue: activity.dropFirst("Preparing ".count).replacingOccurrences(
                            of: " ", with: "_")) != nil
                {
                    self.pilotActivity = nil
                    await self.refreshPipelineStatus()
                } else {
                    self.updatePilotProgress(
                        activity, count: count, total: total, reused: reused, failed: failed)
                }
            }
        }
    }
}
