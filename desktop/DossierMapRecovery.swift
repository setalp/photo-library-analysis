import Foundation

extension DossierMapCommands {
    /// A user retry plans against current assets first. At most one additional
    /// bounded allowance follows; an old publication's queue cannot decide it.
    static func retry(
        workspace: URL, publication: String, resources: EngineResources,
        client: any EngineCalling
    ) async throws -> DossierMapWorkStatus {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let current = try await client.call(
            workspace: workspace,
            arguments: prepare(
                publication: publication, resources: resources, resume: true, prepareRegions: true))
        let status = try decoder.decode(DossierMapWorkStatus.self, from: current)
        guard status.state == .exhausted else { return status }
        let retried = try await client.call(
            workspace: workspace,
            arguments: prepare(
                publication: publication, resources: resources, resume: true, newAllowance: true,
                prepareRegions: true))
        return try decoder.decode(DossierMapWorkStatus.self, from: retried)
    }
}
