// Authored fictional UI mechanics fixture; no photos, truth labels or quality claim.
import AppKit
import Foundation
import SwiftUI

private actor FixtureClient: EngineCalling {
    let publication: Data
    init(_ publication: Data) { self.publication = publication }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        if arguments.first == "publication-status" {
            return Data("{\"publication_id\":\"layout-fixture\"}".utf8)
        }
        guard arguments.first == "published-dossier" else { throw CocoaError(.featureUnsupported) }
        return publication
    }
}
@main struct RenderDossier {
    @MainActor static func main() async throws {
        let fixture =
            try JSONSerialization.jsonObject(
                with: Data(
                    contentsOf: URL(fileURLWithPath: "contracts/predictive-dossier-v1.fixture.json")
                )) as! [String: Any]
        func person(_ id: String, _ label: String, _ days: Int) -> [String: Any] {
            [
                "subject": [
                    "kind": "person", "id": id, "generation": "faces-v1",
                    "membership_revision": "members-1",
                ], "entity_revision": "members-1", "display_label": label, "aliases": [],
                "origin": "face_cluster", "owner": false, "source_subject_links": [],
                "thumbnail_source": NSNull(), "distinct_days": days, "coverage": [:],
            ]
        }
        let snapshot: [String: Any] = [
            "schema_version": "predictive-dossier-v1", "basis_hash": "fixture-basis",
            "entities": [person("p1", "Person 1", 12), person("p2", "Person 2", 7)],
            "predictions": fixture["predictions"]!,
            "summary": [
                [
                    "text":
                        "Person 1 is likely a parent of Person 2, based on an explicit source statement.",
                    "prediction_ids": [],
                    "subjects": [
                        [
                            "kind": "person", "id": "p1", "generation": "faces-v1",
                            "membership_revision": "members-1",
                        ]
                    ],
                ]
            ], "providers": fixture["providers"]!, "identity_lineage": [], "maps": [],
            "animals": [],
        ]
        let body: [String: Any] = [
            "presentation_version": "dossier-presentation-v1",
            "manifest": [
                "schema_version": "predictive-dossier-v1", "publication_id": "layout-fixture",
                "basis_hash": "fixture-basis", "reader_file": "fixture.md",
                "snapshot_file": "fixture.json",
            ], "dossier": snapshot, "reader": "Fictional layout fixture",
        ]
        let client = FixtureClient(try JSONSerialization.data(withJSONObject: body))
        NSApplication.shared.setActivationPolicy(.prohibited)
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 1180, height: 820), styleMask: [.titled],
            backing: .buffered, defer: false)
        let view = NSHostingView(
            rootView: DossierReportWindow(
                workspace: URL(fileURLWithPath: "/fictional/layout"), client: client,
                resources: EngineResources(root: URL(fileURLWithPath: "/fictional/resources")),
                modelDirectory: nil, analysisAssets: AnalysisAssetSetup(client: client)
            ).background(Color.white).environment(\.colorScheme, .light))
        window.contentView = view
        window.orderBack(nil)
        try await Task.sleep(for: .seconds(2))
        view.layoutSubtreeIfNeeded()
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw CocoaError(.fileWriteUnknown)
        }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let png = bitmap.representation(using: .png, properties: [:]) else {
            throw CocoaError(.fileWriteUnknown)
        }
        let destination = URL(
            fileURLWithPath: CommandLine.arguments.dropFirst().first
                ?? ".local/checks/dossier-overview.png")
        try png.write(to: destination)
        window.orderOut(nil)
        print(destination.path)
    }
}
