import Foundation

struct EngineResources: Sendable {
    let root: URL

    private var directory: URL { root.appendingPathComponent("Engine") }
    var executable: URL { directory.appendingPathComponent("library-atlas") }
    var nativeWorker: URL { directory.appendingPathComponent("AtlasNative") }
    var inferenceWorker: URL { directory.appendingPathComponent("AtlasInference") }

    var modelManifest: URL { directory.appendingPathComponent("development-model.json") }
    var analysisAssetSeeds: URL { root.appendingPathComponent("AnalysisAssets", isDirectory: true) }
}
