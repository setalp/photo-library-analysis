import AppKit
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
                    ] {
                        guard FileManager.default.isExecutableFile(atPath: executable.path) else {
                            throw ModelInstallError.message(
                                "Missing bundled executable: \(executable.lastPathComponent)")
                        }
                    }
                    let output: [String: Any] = [
                        "ready": true, "model_revision": manifest.revision,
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

            Window("Face feedback", id: "face-feedback") {
                FaceFeedbackWindow(model: model)
            }
            .defaultSize(width: 940, height: 750)
            .restorationBehavior(.disabled)
            .commandsRemoved()

            WindowGroup("Connected profile", id: "connected-profile", for: URL.self) { report in
                if let published = report.wrappedValue {
                    PilotReportWindow(report: published, client: model.client)
                }
            }
            .defaultSize(width: 1180, height: 820)
            .restorationBehavior(.disabled)
            .commandsRemoved()
        }
    }
#endif
