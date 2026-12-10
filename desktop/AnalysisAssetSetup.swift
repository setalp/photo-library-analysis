import Combine
import CryptoKit
import Foundation

struct AnalysisAssetStatus: Decodable, Sendable {
    struct Animal: Decodable, Sendable {
        let state: String
        let reason: String
        let modelId: String?
        let generation: String?
    }
    struct Maps: Decodable, Sendable {
        struct Region: Decodable, Sendable, Identifiable {
            struct Coverage: Decodable, Sendable {
                let west: Double
                let south: Double
                let east: Double
                let north: Double
            }
            let id: String
            let coverage: Coverage
        }
        let state: String
        let count: Int
        let regions: [Region]
        let reason: String?
    }
    let schemaVersion: String
    let ready: Bool
    let animal: Animal
    let maps: Maps

    var canStart: Bool {
        ready && ["ready_experimental", "ready_accepted"].contains(animal.state)
            && maps.state == "ready" && maps.count > 0
    }
}

/// Reuse installed assets first. Missing assets are restored from verified app
/// resources automatically; no run exists until preparation succeeds.
@MainActor final class AnalysisAssetSetup: ObservableObject {
    @Published private(set) var status: AnalysisAssetStatus?
    @Published private(set) var busy = false
    @Published private(set) var error: String?
    let root: URL
    private let seeds: URL?
    private let client: any EngineCalling
    private var task: Task<Void, Never>?
    var onReady: (() -> Void)?
    var ready: Bool { status?.canStart == true && !busy }

    init(
        client: any EngineCalling, root: URL? = nil, status: AnalysisAssetStatus? = nil,
        seeds: URL? = nil
    ) {
        self.client = client
        self.root =
            root
            ?? FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("LibraryAtlas", isDirectory: true)
        self.status = status
        self.seeds = seeds
    }

    func check() {
        guard task == nil, !busy else { return }
        task = Task {
            defer { task = nil }
            await prepare()
        }
    }
    func prepare() async { await perform(automatic: true) }
    func refresh() async { await perform(automatic: false) }
    func cancel() { task?.cancel() }
    func wait() async { await task?.value }

    private struct Seeds: Decodable {
        struct Map: Decodable {
            let path: String
            let manifestSha256: String
        }
        let schemaVersion: String
        let animalManifest: String
        let animalManifestSha256: String
        let mapPacks: [Map]
    }

    private func installedStatus(workspace: URL) async throws -> AnalysisAssetStatus {
        let data = try await client.call(
            workspace: workspace, arguments: ["analysis-assets-status", "--root", root.path])
        try Task.checkCancellation()
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let value = try decoder.decode(AnalysisAssetStatus.self, from: data)
        guard value.schemaVersion == "analysis-assets-1" else {
            throw preparationError(
                "This app's preparation files are incompatible. Reinstall Library Atlas.")
        }
        return value
    }

    private func preparationError(_ message: String) -> NSError {
        NSError(domain: "AtlasPreparation", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
    }

    private func boundedFile(_ file: URL) throws -> Data {
        let size = try file.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? Int.max
        guard size <= 256 * 1024 else {
            throw preparationError("An app preparation file is invalid. Reinstall Library Atlas.")
        }
        let bytes = try Data(contentsOf: file)
        guard bytes.count <= 256 * 1024 else {
            throw preparationError("An app preparation file changed unexpectedly.")
        }
        return bytes
    }

    private func seedPath(_ relative: String, directory: URL) throws -> URL {
        let parts = relative.split(separator: "/", omittingEmptySubsequences: false)
        guard !parts.isEmpty, parts.allSatisfy({ !$0.isEmpty && $0 != "." && $0 != ".." }) else {
            throw preparationError("An app preparation path is invalid. Reinstall Library Atlas.")
        }
        let base = directory.standardizedFileURL.resolvingSymlinksInPath()
        let path = base.appendingPathComponent(relative).standardizedFileURL
            .resolvingSymlinksInPath()
        guard path.path.hasPrefix(base.path + "/") else {
            throw preparationError("An app preparation path leaves its resource folder.")
        }
        return path
    }

    private func verifyManifest(_ file: URL, digest: String) throws {
        let actual = SHA256.hash(data: try boundedFile(file)).map { String(format: "%02x", $0) }
            .joined()
        guard actual == digest else {
            throw preparationError(
                "An app preparation file failed verification. Reinstall Library Atlas.")
        }
    }

    private func installArguments(_ status: AnalysisAssetStatus) throws -> [String] {
        guard let seeds,
            FileManager.default.fileExists(
                atPath: seeds.appendingPathComponent("catalog.json").path)
        else {
            throw preparationError(
                "Required app resources are missing. Reinstall the complete Library Atlas app, then try again."
            )
        }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let catalog = try decoder.decode(
            Seeds.self, from: boundedFile(seeds.appendingPathComponent("catalog.json")))
        guard catalog.schemaVersion == "analysis-asset-seeds-1", !catalog.mapPacks.isEmpty,
            catalog.mapPacks.count <= 64
        else {
            throw preparationError(
                "This app's preparation catalog is invalid. Reinstall Library Atlas.")
        }
        var args = ["install-analysis-assets", "--root", root.path]
        if !["ready_experimental", "ready_accepted"].contains(status.animal.state) {
            let manifest = try seedPath(catalog.animalManifest, directory: seeds)
            try verifyManifest(manifest, digest: catalog.animalManifestSha256)
            args += ["--animal-manifest", manifest.path]
        }
        if status.maps.state != "ready" || status.maps.count == 0 {
            for map in catalog.mapPacks {
                let path = try seedPath(map.path, directory: seeds)
                let manifest = try seedPath(map.path + "/manifest.json", directory: seeds)
                try verifyManifest(manifest, digest: map.manifestSha256)
                args += ["--map-pack", path.path]
            }
        }
        guard args.count > 3 else {
            throw preparationError("Library Atlas could not verify its local resources. Try again.")
        }
        return args
    }

    private func perform(automatic: Bool) async {
        guard !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            // These global commands never open a run or create this placeholder.
            let workspace = root.appendingPathComponent("Preparation")
            var value = try await installedStatus(workspace: workspace)
            if automatic && !value.canStart {
                let args = try installArguments(value)
                _ = try await client.call(workspace: workspace, arguments: args)
                value = try await installedStatus(workspace: workspace)
                guard value.canStart else {
                    throw preparationError(
                        "Library Atlas could not finish preparing its local resources. Try again.")
                }
            }
            status = value
            busy = false
            if value.canStart { onReady?() }
        } catch {
            guard !Task.isCancelled else { return }
            status = nil
            self.error = error.localizedDescription
        }
    }
}
