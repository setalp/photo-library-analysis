import Foundation

struct DossierMapCoordinate: Codable, Sendable {
    let latitudeDeg: Double
    let longitudeDeg: Double
}
struct DossierMapBounds: Codable, Sendable {
    let west: Double
    let south: Double
    let east: Double
    let north: Double
}
struct DossierMapViewport: Codable, Sendable {
    let policy: String
    let center: DossierMapCoordinate
    let mercatorWidthM: Double
    let mercatorHeightM: Double
    let bounds: DossierMapBounds
}
struct DossierMapArtifact: Codable, Sendable {
    let path: String
    let sha256: String
    let bytes: UInt64
    let width: Int
    let height: Int
    let scale: Int
    let renderInputHash: String
    let rendererSha256: String
}
struct DossierMapCard: Codable, Identifiable, Sendable {
    enum State: String, Codable, Sendable {
        case ready
        case missingGeometry = "missing_geometry"
        case missingPack = "missing_pack"
        case rendererUnavailable = "renderer_unavailable"
        case renderDeferred = "render_deferred"
        case renderFailed = "render_failed"
    }
    let targetId: String
    let siteId: String
    let state: State
    let reason: String?
    let viewport: DossierMapViewport?
    let renderInputHash: String?
    let packManifestHash: String?
    let attribution: [String]
    let artifacts: [DossierMapArtifact]
    var id: String { targetId }
    var statusLabel: String {
        switch state {
        case .ready: return "Saved local map"
        case .missingGeometry: return "Location described in sources"
        case .missingPack: return "Detailed map unavailable"
        case .rendererUnavailable: return "Detailed map unavailable"
        case .renderDeferred: return "Detailed map queued"
        case .renderFailed: return "Detailed map unavailable"
        }
    }
    var detail: String {
        switch state {
        case .missingGeometry: return "The sources do not support a precise map location."
        case .missingPack:
            return
                "Detailed local map data is not prepared for this region. The location and its sources remain visible."
        case .rendererUnavailable:
            return
                "A required app resource is missing. Reinstall Library Atlas to restore detailed maps."
        case .renderDeferred:
            return "This map has not been rendered yet. Its location and sources remain available."
        case .renderFailed:
            return "This map could not be prepared. The location and its sources remain available."
        case .ready: return ""
        }
    }
    func artifact(displayScale: Double) -> DossierMapArtifact? {
        let valid = artifacts.filter {
            (1...2).contains($0.scale) && $0.width == 360 * $0.scale
                && $0.height == 224 * $0.scale && $0.renderInputHash == renderInputHash
        }
        let requested = displayScale > 1 ? 2 : 1
        return valid.first(where: { $0.scale == requested })
            ?? valid.sorted { $0.scale > $1.scale }.first
    }
}
struct DossierMapWorkStatus: Decodable, Sendable {
    enum State: String, Decodable, Sendable { case pending, running, paused, complete, exhausted }
    let schemaVersion: String
    let publicationId: String
    let state: State
    let pending: Int
    let terminal: Int
    let remainingMs: UInt64
    let allowanceGeneration: UInt32
    let latestMapPublicationId: String?
}

extension EngineResources {
    var mapWorker: URL { executable.deletingLastPathComponent().appendingPathComponent("AtlasMap") }
    static var mapPacksDirectory: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("LibraryAtlas/MapPacks", isDirectory: true)
    }
}

/// Arguments use the same engine resource and support directories as the app.
enum DossierMapCommands {
    static func importPack(_ source: URL, packs: URL = EngineResources.mapPacksDirectory)
        -> [String]
    {
        ["import-map-pack", source.path, "--packs", packs.path]
    }
    static func status(publication: String) -> [String] {
        ["map-work-status", publication]
    }
    /// With `model`, a place renamed by map work rewrites the profile.
    static func prepare(
        publication: String, resources: EngineResources,
        packs: URL? = nil, resume: Bool = false,
        newAllowance: Bool = false, prepareRegions: Bool = false, model: URL? = nil
    ) -> [String] {
        var args = [
            "prepare-publication-maps", publication,
            "--map-worker", resources.mapWorker.path,
        ]
        if let packs { args += ["--packs", packs.path] }
        if let model {
            args += ["--inference-worker", resources.inferenceWorker.path, "--model", model.path]
        }
        if prepareRegions { args.append("--prepare-regions") }
        if resume { args.append("--resume") }
        if newAllowance { args.append("--new-allowance") }
        return args
    }
}
