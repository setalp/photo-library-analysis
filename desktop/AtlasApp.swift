import AppKit
import CryptoKit
import Darwin
import Foundation
import SwiftUI
import UniformTypeIdentifiers

#if !ATLAS_DESKTOP_TEST
    @MainActor final class AtlasApplicationDelegate: NSObject, NSApplicationDelegate {
        let model: AtlasModel
        private var terminating = false

        override init() {
            if CommandLine.arguments.contains("--check-installation") {
                do {
                    let resources = EngineResources(root: Bundle.main.resourceURL!)
                    let manifest = try ModelManifest(
                        data: Data(contentsOf: resources.modelManifest))
                    for executable in [
                        resources.executable, resources.nativeWorker, resources.inferenceWorker,
                        resources.mapWorker,
                    ] {
                        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
                            throw ModelInstallError.message(
                                "Missing bundled executable: \(executable.lastPathComponent)")
                        }
                    }
                    let distribution =
                        try JSONSerialization.jsonObject(
                            with: Data(
                                contentsOf: resources.root.appendingPathComponent(
                                    "analysis-assets-distribution.json"))) as? [String: Any]
                    guard
                        distribution?["schema_version"] as? String
                            == "analysis-assets-distribution-1",
                        let state = distribution?["state"] as? String,
                        ["bundled", "unavailable"].contains(state)
                    else {
                        throw ModelInstallError.message(
                            "Missing or invalid automatic preparation resources")
                    }
                    let preparationAvailable = state == "bundled"
                    if preparationAvailable {
                        let catalog = try Data(
                            contentsOf: resources.analysisAssetSeeds.appendingPathComponent(
                                "catalog.json"))
                        let digest = SHA256.hash(data: catalog).map { String(format: "%02x", $0) }
                            .joined()
                        guard digest == distribution?["catalog_sha256"] as? String else {
                            throw ModelInstallError.message(
                                "Automatic preparation catalog failed verification")
                        }
                    }
                    let output: [String: Any] = [
                        "ready": preparationAvailable,
                        "automatic_preparation_available": preparationAvailable,
                        "model_revision": manifest.revision,
                        "model_download_bytes": manifest.totalBytes,
                        "minimum_memory_bytes": 16 * 1024 * 1024 * 1024,
                        "minimum_macos": "15.0", "supported_hardware": AtlasHardware.issue() == nil,
                    ]
                    print(
                        String(
                            decoding: try JSONSerialization.data(
                                withJSONObject: output, options: [.sortedKeys]), as: UTF8.self))
                    exit(0)
                } catch {
                    fputs("Library Atlas installation: \(error.localizedDescription)\n", stderr)
                    exit(1)
                }
            }
            model = AtlasModel()
            super.init()
        }

        func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
            guard !terminating else { return .terminateLater }
            terminating = true
            Task {
                await model.shutdown()
                sender.reply(toApplicationShouldTerminate: true)
            }
            return .terminateLater
        }
    }

    @main struct LibraryAtlasApp: App {
        @NSApplicationDelegateAdaptor(AtlasApplicationDelegate.self) private var delegate
        private var model: AtlasModel { delegate.model }
        var body: some Scene {
            WindowGroup("Library Atlas") {
                AtlasView(model: model)
            }
            .defaultSize(width: 860, height: 610)

            Window("People and animals", id: "face-feedback") {
                FaceFeedbackWindow(model: model)
            }
            .defaultSize(width: 940, height: 750)
            .restorationBehavior(.disabled)
            .commandsRemoved()

            WindowGroup("Connected profile", id: "connected-profile", for: URL.self) { report in
                if let published = report.wrappedValue {
                    DossierReportWindow(
                        workspace: published.deletingLastPathComponent(), client: model.client,
                        resources: model.resources, model: { model.modelDirectory })
                }
            }
            .defaultSize(width: 1180, height: 820)
            .restorationBehavior(.disabled)
            .commandsRemoved()

            Window("Set up your AI dossier", id: "cloud-setup") {
                CloudSetupView(cloud: model.cloud)
            }
            .defaultSize(width: 860, height: 860)
            .restorationBehavior(.disabled)
            .commandsRemoved()

            Window("AI dossier", id: "cloud-dossier") {
                CloudDossierWindow(cloud: model.cloud)
            }
            .defaultSize(width: 1180, height: 860)
            .restorationBehavior(.disabled)
            .commandsRemoved()
        }
    }
#endif
