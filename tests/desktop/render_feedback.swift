// Fictional UI layout fixture only; no household accuracy claim.
import AppKit
import Foundation
import SwiftUI

private struct FixtureEngine: EngineCalling {
    func resetCancellation() {}
    func cancel() {}
    func shutdown() async {}
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        guard arguments[0] == "suggest-people" else { return Data("{}".utf8) }
        let pairs: [[String: Any]] = (1...5).map { i in
            [
                "person_id": "person-\(i)", "reference_face": "face-0-0",
                "candidate_face": "face-\(i)-0", "strong": i < 4, "same_google_photos_name": i == 1,
            ]
        }
        return try JSONSerialization.data(withJSONObject: [
            "person": "person-0", "revision": "p", "different_from": [],
            "suggestions": Array(pairs.prefix(4)), "ranked": pairs,
        ])
    }
}

@main struct RenderFeedback {
    @MainActor static func main() async throws {
        NSApplication.shared.setActivationPolicy(.prohibited)
        let root = URL(fileURLWithPath: "/fictional/feedback")
        let model = AtlasModel(
            resources: root, loadArguments: false, client: FixtureEngine(),
            modelSetup: ModelSetup(installer: nil, requirementError: nil))
        model.workspace = root
        model.modelDirectory = root
        model.runVersion = "atlas-feedback-dossier-4"
        model.pilotState = .awaitingFaceReview
        model.pilotPhase = .faceReview
        model.hasFreshPipeline = true
        model.people = (0..<6).map { index in
            Person(
                id: "person-\(index)", label: index == 0 ? "Alex Lee" : nil, owner: index == 0,
                distinctAssets: 12 - index,
                faces: (0..<(12 - index)).map {
                    .init(id: "face-\(index)-\($0)", asset: "photo-\(index)-\($0)", thumbnail: "")
                }, differentFrom: [])
        }
        var groups = (0..<4).map { index in
            AnimalReviewGroup(
                id: "animal-\(index)", label: index == 0 ? "Miso" : nil,
                species: index == 3 ? "dog" : "cat", sightings: 8 - index,
                photoIds: Set((0..<(8 - index)).map { "animal-\(index)-\($0)" }),
                incompatibleGroups: [], hasConflictingSightings: false, distinctDays: 4,
                thumbnails: ["", "", ""], members: ["sighting-\(index)"], predecessors: [])
        }
        for i in groups.indices {
            groups[i].thumbnailSources = (0..<3).map {
                .init(sourceId: "group-\(i)-\($0)", observationId: "sample-\(i)-\($0)")
            }
        }
        groups[0].suggestedGroups = [
            .init(
                id: groups[1].id, cosine: 0.3, basis: "appearance_ranking_not_identity",
                hint: "mutual_best"),
            .init(id: groups[2].id, cosine: 0.2, basis: "appearance_ranking_not_identity"),
        ]
        groups[1].suggestedGroups = [
            .init(
                id: groups[0].id, cosine: 0.3, basis: "appearance_ranking_not_identity",
                hint: "mutual_best")
        ]
        groups[1].groupingBasis = "appearance_candidate"
        let animals = AnimalReviewSnapshot(
            schemaVersion: "animal-review-1", revision: "fixture",
            ready: true, reason: nil, canUndo: true, embedded: 4, total: 4, groups: groups,
            hidden: [], lastHidden: nil, sequence: 0)
        model.people[1].suggestedName = "Alex Lee"
        let snapshot = ReviewSnapshot(
            people: .init(
                revision: "p", groups: model.people, sequence: 0, undoSequence: nil, undoAction: nil
            ), animals: animals, token: "summary", noFacesFound: false)
        model.adoptReview(ReviewCatalog(snapshot))
        func render<V: View>(_ rootView: V, _ name: String, width: CGFloat, height: CGFloat)
            async throws
        {
            let window = NSWindow(
                contentRect: NSRect(x: 0, y: 0, width: width, height: height), styleMask: [.titled],
                backing: .buffered, defer: false)
            let view = NSHostingView(
                rootView: rootView.background(Color(nsColor: .windowBackgroundColor)).environment(
                    \.colorScheme, .light))
            window.contentView = view
            window.orderBack(nil)
            try await Task.sleep(for: .milliseconds(400))
            view.layoutSubtreeIfNeeded()
            let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds)!
            view.cacheDisplay(in: view.bounds, to: bitmap)
            try bitmap.representation(using: .png, properties: [:])!.write(
                to: URL(fileURLWithPath: ".local/checks/\(name).png"))
            window.orderOut(nil)
        }
        try await render(
            FaceFeedbackWindow(model: model), "combined-feedback", width: 900, height: 720)
        try await render(
            FaceFeedbackWindow(model: model), "combined-feedback-compact", width: 700, height: 600)
        for row in [FeedbackIdentity.animal(groups[0]), FeedbackIdentity.person(model.people[0])] {
            let draft = ReviewDraft(row)
            draft.reload(model.catalog!, pending: [], workspace: root, client: model.client)
            if row.domain == .person {
                draft.toggle(.person(model.people[1]))
                draft.toggle(.person(model.people[3]))
            }
            try await render(
                ReviewEditor(model: model, draft: draft), row.domain.rawValue + "-editor",
                width: 850, height: 675)
        }
        try await render(
            ReviewSummary(model: model, catalog: model.catalog!), "feedback-summary", width: 760,
            height: 640)
        model.pilotState = .running
        model.pilotPhase = .scoutFinal
        model.busy = true
        model.analysisActive = true
        model.overallETA = 39600
        model.etaKind = "initial_images"
        model.percent = 2
        try await render(AtlasView(model: model), "early-estimate", width: 700, height: 500)
        print("Rendered fictional unified feedback at two sizes, animal editor and early estimate.")
    }
}
