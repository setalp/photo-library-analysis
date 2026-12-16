import Foundation

extension DossierMapCommands {
    /// True while another Atlas process (an analysis run) holds this
    /// workspace's lock. Map preparation then waits instead of failing with
    /// "workspace is busy". Only a non-blocking probe: it never waits.
    static func workspaceBusy(_ workspace: URL) -> Bool {
        let descriptor = open(
            workspace.appendingPathComponent("atlas.lock").path, O_RDONLY | O_CLOEXEC)
        guard descriptor >= 0 else { return false }
        defer { close(descriptor) }
        if flock(descriptor, LOCK_EX | LOCK_NB) == 0 {
            flock(descriptor, LOCK_UN)
            return false
        }
        return errno == EWOULDBLOCK
    }

    /// The engine's message when another process holds the workspace.
    static func isWorkspaceBusy(_ error: Error) -> Bool {
        let text = (error as? EngineFailure)?.diagnostics ?? error.localizedDescription
        return text.contains("workspace is busy")
    }

    /// A user retry plans against current assets first. At most one additional
    /// bounded allowance follows; an old publication's queue cannot decide it.
    /// Map work saves a new report as it goes and only the latest is kept, so
    /// the second attempt continues the report the first one saved.
    /// With `model`, a place the maps rename rewrites the written profile.
    static func retry(
        workspace: URL, publication: String, resources: EngineResources,
        client: any EngineCalling, model: URL? = nil
    ) async throws -> DossierMapWorkStatus {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let current = try await client.call(
            workspace: workspace,
            arguments: prepare(
                publication: publication, resources: resources, resume: true, prepareRegions: true,
                model: model))
        let status = try decoder.decode(DossierMapWorkStatus.self, from: current)
        guard status.state == .exhausted else { return status }
        try Task.checkCancellation()
        let retried = try await client.call(
            workspace: workspace,
            arguments: prepare(
                publication: status.latestMapPublicationId ?? status.publicationId,
                resources: resources, resume: true, newAllowance: true, prepareRegions: true,
                model: model))
        return try decoder.decode(DossierMapWorkStatus.self, from: retried)
    }
}
