import AppKit
import Combine
import Foundation

private let animalFixture =
    #"{"schema_version":"animal-review-1","revision":"r1","ready":true,"reason":null,"can_undo":true,"embedded":3,"total":3,"groups":[{"id":"cat-a","label":null,"species":"cat","sightings":2,"distinct_days":2,"thumbnails":[],"members":["a","b"],"predecessors":[]},{"id":"cat-b","label":null,"species":"cat","sightings":1,"distinct_days":1,"thumbnails":[],"members":["c"],"predecessors":[]}]}"#
private actor FeedbackEngine: EngineCalling {
    var requests: [[String]] = []
    var holdRead = false
    var heldRead: CheckedContinuation<Data, Error>?
    var heldEdit: CheckedContinuation<Data, Error>?
    var reading: Bool { heldRead != nil }
    var editing: Bool { heldEdit != nil }
    var continued = false
    var noFacesFound = false
    func setNoFacesFound(_ value: Bool) { noFacesFound = value }
    var revision = "r1"
    func setRevision(_ value: String) { revision = value }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func setHoldRead() { holdRead = true }
    func finishRead() {
        heldRead?.resume(returning: Data(animalFixture.utf8))
        heldRead = nil
        holdRead = false
    }
    func finishEdit(fails: Bool, updatedReview: Bool = false) {
        if fails {
            heldEdit?.resume(throwing: CocoaError(.fileWriteUnknown))
        } else if updatedReview {
            revision = "r3"
            let snapshot = animalFixture.replacingOccurrences(of: "r1", with: revision)
            heldEdit?.resume(returning: Data(snapshot.utf8))
        } else {
            heldEdit?.resume(returning: Data("{}".utf8))
        }
        heldEdit = nil
    }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        requests.append(arguments)
        switch arguments[0] {
        case "animal-review":
            if holdRead { return try await withCheckedThrowingContinuation { heldRead = $0 } }
            return Data(animalFixture.replacingOccurrences(of: "r1", with: revision).utf8)
        case "animal-feedback": return try await withCheckedThrowingContinuation { heldEdit = $0 }
        case "publication-status":
            return Data(
                #"{"schema_version":"publication-status-v2","publication_id":null,"dossier_available":false,"current_version":false}"#
                    .utf8)
        case "pilot-status":
            return Data(
                (continued
                    ? #"{"available":true,"plan":{"version":"atlas-feedback-dossier-4","state":"complete","stage":"finished","percent":2,"completed":["export"]}}"#
                    : #"{"available":true,"identity_review_ready":true,"no_faces_found":\#(noFacesFound),"remaining_estimate_seconds":null,"plan":{"version":"atlas-feedback-dossier-4","state":"awaiting_face_review","stage":"face_review","percent":2,"completed":["import","scout_final"]}}"#)
                    .utf8)
        // Continue needs exactly one person marked "This is me".
        case "people":
            return Data(
                #"[{"id":"0","label":null,"owner":true,"distinct_assets":1,"different_from":[],"faces":[{"id":"face0","asset":"asset0","thumbnail":""}]}]"#
                    .utf8)
        case "run-pilot":
            continued = true
            return Data("{}".utf8)
        default: return Data("{}".utf8)
        }
    }
}
@main struct CheckCombinedFeedback {
    @MainActor static func wait(_ predicate: () async -> Bool) async throws {
        let deadline = Date().addingTimeInterval(10)
        while !(await predicate()) {
            precondition(Date() < deadline, "Feedback request stalled")
            try await Task.sleep(for: .milliseconds(10))
        }
    }
    @MainActor static func main() async throws {
        let client = FeedbackEngine()
        let root = URL(fileURLWithPath: "/fictional/combined-feedback")
        let suite = "LibraryAtlas.combined.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let model = AtlasModel(
            resources: root, loadArguments: false, pilotDefaults: defaults,
            client: client, modelSetup: ModelSetup(installer: nil, requirementError: nil))
        model.workspace = root
        model.modelDirectory = root
        await model.refreshPipelineStatus()
        precondition(model.hasCombinedFeedback && model.showingFaceFeedback)
        model.runVersion = "atlas-feedback-dossier-4"
        precondition(model.hasCombinedFeedback)
        await model.refreshPipelineStatus()
        precondition(!model.canFinishFaceReview, "Continue opened before animal snapshot arrived")
        try await model.refreshAnimals()
        precondition(model.animalReview.snapshot?.groups.count == 2 && model.people.isEmpty)
        // Hiding every group found is not the same as a scan that found no
        // face: Continue still needs someone marked ‘This is me’.
        precondition(
            !model.canFinishFaceReview && !model.continuesWithoutOwner,
            "An empty list alone must not allow Continue without an owner")
        await client.setNoFacesFound(true)
        await model.refreshPipelineStatus()
        precondition(model.noFacesFound && model.people.isEmpty)
        precondition(model.canFinishFaceReview, "With no faces found there is no one to mark")
        precondition(model.continuesWithoutOwner, "Continue without an owner is confirmed first")
        await client.setNoFacesFound(false)
        await model.refreshPipelineStatus()
        precondition(!model.noFacesFound)
        model.people = [
            Person(
                id: "0", label: nil, owner: false, distinctAssets: 1, faces: [], differentFrom: [])
        ]
        precondition(!model.canFinishFaceReview, "Continue needs one person marked ‘This is me’")
        model.people = [
            Person(
                id: "0", label: nil, owner: true, distinctAssets: 1, faces: [], differentFrom: [])
        ]
        precondition(model.canFinishFaceReview, "Names stay optional once ‘This is me’ is chosen")
        var availabilityChanges = 0
        let availabilityObserver = model.animalReview.objectWillChange.sink {
            availabilityChanges += 1
        }
        model.syncReviewAvailability()
        model.syncReviewAvailability()
        model.reviewLockedByPreview = false
        precondition(
            availabilityChanges == 0, "Unchanged pipeline availability invalidated the unified grid"
        )
        availabilityObserver.cancel()
        var snapshotChanges = 0
        let snapshotObserver = model.animalReview.$snapshot.dropFirst().sink { _ in
            snapshotChanges += 1
        }
        try await model.refreshAnimals()
        precondition(snapshotChanges == 0, "An unchanged animal snapshot was republished")
        snapshotObserver.cancel()

        // One collection must keep ID namespaces, owner status and merge types separate.
        let cat = model.animalReview.snapshot!.groups[0]
        let secondCat = model.animalReview.snapshot!.groups[1]
        let person = Person(
            id: cat.id, label: "Alex", owner: true, distinctAssets: 5, faces: [], differentFrom: [])
        let secondPerson = Person(
            id: "another-person", label: nil, owner: false, distinctAssets: 2, faces: [],
            differentFrom: [])
        let differentPerson = Person(
            id: "different", label: nil, owner: false, distinctAssets: 1, faces: [],
            differentFrom: [person.id])
        let dog = AnimalReviewGroup(
            id: "dog", label: "Miso", species: "dog", sightings: 3, distinctDays: 2, thumbnails: [],
            members: [], predecessors: [])
        let identities = FeedbackIdentity.prioritized(
            people: [person, secondPerson], animals: [cat, dog])
        precondition(
            identities.count == 4 && Set(identities.map(\.id)).count == 4, "People/pet ID collision"
        )
        precondition(identities.filter { $0.matches("cat") }.map(\.id) == ["animal/cat-a"])
        precondition(identities.filter { $0.matches("You") }.map(\.id) == ["person/cat-a"])
        precondition(
            FeedbackIdentity.named(identities, recentPerson: nil, recentAnimal: dog.id).map(\.id)
                == ["person/cat-a", "animal/dog"])
        precondition(!FeedbackIdentity.person(person).canMerge(with: .animal(cat)))
        precondition(!FeedbackIdentity.animal(cat).canMerge(with: .animal(dog)))
        precondition(!FeedbackIdentity.person(person).canMerge(with: .person(differentPerson)))
        model.openFeedbackMerge([.person(person), .animal(cat)])
        model.openFeedbackMerge([.animal(cat), .animal(dog)])
        model.openFeedbackMerge([.person(person), .person(differentPerson)])
        precondition(model.personToEdit == nil && model.animalToEdit == nil)
        model.openFeedbackMerge([.person(secondPerson), .person(person)])
        precondition(
            model.personToEdit?.id == person.id && model.preselectedMergeGroups == [secondPerson.id]
        )
        model.personToEdit = nil
        model.openFeedbackMerge([.animal(secondCat), .animal(cat)])
        precondition(
            model.animalToEdit?.id == cat.id && model.preselectedAnimalMergeGroups == [secondCat.id]
        )
        model.openAnimalReview(cat)
        precondition(
            model.preselectedAnimalMergeGroups.isEmpty,
            "Previous merge selection leaked into another edit")
        let namedCat = AnimalReviewGroup(
            id: "named-cat", label: "Miso", species: "cat", sightings: 1, distinctDays: 1,
            thumbnails: [], members: [], predecessors: [])
        var animalName = AnimalNameDraft()
        animalName.update(primary: cat, merging: [namedCat])
        precondition(
            animalName.value == "Miso",
            "Merging into an unnamed animal discarded the selected animal's name")
        animalName.update(primary: cat, merging: [])
        precondition(animalName.value.isEmpty, "Deselection retained a different animal's name")
        animalName.edit("New name")
        animalName.update(primary: cat, merging: [namedCat])
        precondition(animalName.value == "New name")
        animalName.edit("")
        animalName.update(primary: cat, merging: [namedCat])
        precondition(animalName.value.isEmpty, "Intentional name removal was overwritten")
        var suggested = cat
        suggested.suggestedGroups = [
            .init(id: secondCat.id, cosine: 0.7, basis: "appearance_ranking_not_identity")
        ]
        let manyPhotos = AnimalReviewGroup(
            id: "cat-many", label: nil, species: "cat", sightings: 10, distinctDays: 3,
            thumbnails: [], members: [], predecessors: [])
        precondition(
            AnimalReviewMatches.ranked(
                [cat, manyPhotos, dog, secondCat], for: suggested, query: ""
            ).map(\.id) == [secondCat.id, manyPhotos.id])
        precondition(cat.suggestedGroups == nil, "Legacy review payload no longer decodes")
        precondition(AnimalReviewMatches.likely(for: suggested, in: [secondCat]) == nil)
        precondition(!AnimalReviewMatches.isStrong(secondCat, for: suggested))
        var hinted = cat
        hinted.suggestedGroups = [
            .init(
                id: manyPhotos.id, cosine: 0.2, basis: "appearance_ranking_not_identity",
                hint: "ranked_best_by_other"),
            .init(
                id: secondCat.id, cosine: 0.15, basis: "appearance_ranking_not_identity",
                hint: "best"),
            .init(id: dog.id, cosine: 0.1, basis: "appearance_ranking_not_identity"),
        ]
        precondition(
            AnimalReviewMatches.likely(for: hinted, in: [cat, manyPhotos, dog, secondCat])?.id
                == secondCat.id, "The group's own nearest match must lead the proactive hint")
        precondition(AnimalReviewMatches.isStrong(manyPhotos, for: hinted))
        precondition(!AnimalReviewMatches.isStrong(dog, for: hinted))
        let namedHinted = AnimalReviewGroup(
            id: hinted.id, label: "Rex", species: hinted.species, sightings: 1, distinctDays: 1,
            thumbnails: [], members: [], predecessors: [], suggestedGroups: hinted.suggestedGroups)
        precondition(
            AnimalReviewMatches.likely(for: namedHinted, in: [secondCat]) == nil,
            "Named groups do not need a proactive hint")
        let plan = AnimalReviewMatches.mergePlan(manyPhotos, namedHinted)
        precondition(
            plan.keep.id == namedHinted.id && plan.merging.id == manyPhotos.id
                && plan.name == "Rex", "Hint merge must keep the named group and its name")
        let unnamedPlan = AnimalReviewMatches.mergePlan(cat, manyPhotos)
        precondition(unnamedPlan.keep.id == manyPhotos.id && unnamedPlan.name.isEmpty)
        let legacySuggestion = try JSONDecoder().decode(
            AnimalReviewSuggestion.self,
            from: Data(#"{"id":"x","cosine":0.5,"basis":"appearance_ranking_not_identity"}"#.utf8))
        precondition(legacySuggestion.hint == nil, "Older suggestion payloads must still decode")
        model.openAnimalReview(model.animalReview.snapshot!.groups[0], merging: ["cat-b"])
        precondition(!model.canFinishFaceReview)
        model.saveAnimalReview(keep: "cat-a", merging: ["cat-b"], name: "  Miso  ")
        try await wait { await client.editing }
        precondition(model.reviewBusy && !model.canFinishFaceReview && !model.animalReview.canSave)
        let requests = await client.requests
        let edit = requests.last!
        let payload = try JSONSerialization.jsonObject(with: Data(edit[2].utf8)) as! [String: Any]
        precondition(
            edit[0] == "animal-feedback" && payload["expected_revision"] as? String == "r1")
        precondition(
            payload["label"] as? String == "Miso" && payload["merging"] as? [String] == ["cat-b"])
        await client.finishEdit(fails: true)
        try await wait { !model.reviewBusy }
        precondition(
            model.animalToEdit?.id == "cat-a" && model.animalReview.error != nil,
            "Failed save discarded the animal editor")
        // Reload inside a failed editor keeps the draft target/selection and advances its revision.
        await client.setRevision("r2")
        try await model.refreshAnimals()
        precondition(
            model.animalReview.snapshot?.revision == "r2" && model.animalToEdit?.id == "cat-a")
        precondition(model.preselectedAnimalMergeGroups == ["cat-b"])
        model.saveAnimalReview(keep: "cat-a", merging: ["cat-b"], name: "Miso")
        try await wait { await client.editing }
        let retry = await client.requests.last!
        let retryPayload =
            try JSONSerialization.jsonObject(with: Data(retry[2].utf8)) as! [String: Any]
        precondition(
            retryPayload["expected_revision"] as? String == "r2"
                && retryPayload["label"] as? String == "Miso")
        precondition(retryPayload["merging"] as? [String] == ["cat-b"])
        await client.finishEdit(fails: false, updatedReview: true)
        try await wait { !model.reviewBusy }
        let lastCommand = await client.requests.last?.first
        precondition(lastCommand == "animal-feedback")
        precondition(model.animalReview.snapshot?.revision == "r3")
        precondition(model.reviewNotice == "Animal feedback saved.")
        precondition(
            model.animalToEdit == nil && model.canFinishFaceReview
                && model.animalReview.recentGroup == "cat-a")
        model.undoAnimalFeedback()
        try await wait { await client.editing }
        let undo = await client.requests.last!
        let undoPayload =
            try JSONSerialization.jsonObject(with: Data(undo[2].utf8)) as! [String: Any]
        precondition(undoPayload["action"] as? String == "undo")
        await client.finishEdit(fails: false)
        try await wait { !model.reviewBusy }
        precondition(model.finishFaceReview())
        try await wait { !model.working }
        let run = await client.requests.first { $0.first == "run-pilot" }!
        precondition(
            run.contains("--finish-identity-review") && !run.contains("--analysis-assets")
                && !run.contains("--identity-feedback"))
        // After Continue, people and pets are final.
        await model.refreshPipelineStatus()
        precondition(
            model.pilotState != .awaitingFaceReview && !model.canReviewPeople
                && !model.animalReview.allowed, "Review stayed editable after Continue")
        // A delayed read from the previous workspace may not populate a new run.
        model.runVersion = "atlas-feedback-dossier-3"
        precondition(!model.hasCombinedFeedback, "Older run versions are no longer supported")
        model.runVersion = "atlas-feedback-dossier-4"
        precondition(model.hasCombinedFeedback)
        await client.setHoldRead()
        let stale = Task { try await model.refreshAnimals() }
        try await wait { await client.reading }
        model.workspace = root.appendingPathComponent("new-run")
        await client.finishRead()
        try await stale.value
        precondition(
            model.animalReview.snapshot == nil && !model.animalReview.loading
                && model.runVersion == nil)
        model.pilotPhase = .reconcile
        model.updatePilotProgress("Looking at people together", count: 79, total: 79, reused: 2, failed: 1)
        precondition(model.pilotActivity == "Looking at people together · 79 of 79 · 2 reused · 1 failed")
        model.updatePilotProgress("dossier_enrichment", count: 8, total: 8, reused: 0, failed: 0)
        precondition(model.pilotPhaseFraction == 0)
        model.updatePilotProgress("Dossier follow-up", count: 1, total: 2, reused: 1, failed: 0)
        precondition(model.pilotActivity == "Analysing follow-up photos · 1 of 2 · 1 reused")
        model.updatePilotProgress("Profile skipped for too few findings", count: 1, total: 1, reused: 0, failed: 0)
        precondition(model.pilotActivity == "Profile skipped for too few findings")
        precondition(model.pilotPhaseFraction == 0)
        precondition(PilotTimeLabel.text(phase: .finished, state: .pending, running: true, eta: nil, kind: nil) == "Checking the saved report…")
        precondition(
            PilotTimeLabel.text(phase: .import, state: .running, running: true, eta: nil, kind: nil)
                == "Reading archives…")
        precondition(
            PilotTimeLabel.text(
                phase: .scoutFinal, state: .running, running: true, eta: 3600,
                kind: "initial_images"
            ).hasPrefix("Initial image estimate:"))
        precondition(
            PilotTimeLabel.text(
                phase: .observe, state: .running, running: true, eta: 120, kind: "measured_images"
            ).hasPrefix("Images:"))
        precondition(
            PilotTimeLabel.text(
                phase: .faceReview, state: .awaitingFaceReview, running: true, eta: 3600,
                kind: "initial_images") == "Waiting for your feedback")
        precondition(
            PilotTimeLabel.text(
                phase: .documents, state: .running, running: true, eta: nil, kind: nil)
                == "Connecting evidence…")
        print(
            "Combined feedback: unified identity search, type-safe merge selection, ranked animal matches, guarded save/merge/undo, stale reads, empty-name Continue, pinned resume, and scoped early/measured time labels passed."
        )
    }
}
