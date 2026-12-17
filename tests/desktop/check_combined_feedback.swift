import AppKit
import Foundation

// Deliberately publish the write before acknowledging it. The editor must
// never rank an old revision in the gap between those two events.
private actor FeedbackEngine: EngineCalling {
    enum Delay { case reply, ranking, read, failWrite, failRead, lostReply }
    var delay: Delay?
    var gate: CheckedContinuation<Void, Never>?
    var waiting: Bool { gate != nil }
    var requests: [[String]] = []
    var receipts: [String: Data] = [:]
    var peopleRevision = 0
    var petRevision = 0
    var hidden = Set<String>()
    var named: [String: String] = [:]
    var finished = false
    var replace = ""
    var owner = "a"
    var noFaces = false
    var block = false
    var rejectedBeforeCut = false
    func rejectUntilCut() { rejectedBeforeCut = true }
    var separateCandidates = false
    func markCandidatesDifferent() { separateCandidates = true }
    var quit = false
    var photoRequests = 0
    var petRequests = 0
    var races = 0
    var token: String { "p\(peopleRevision)-a\(petRevision)" }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async { quit = true }
    func hold(_ action: Delay) { delay = action }
    func release() {
        gate?.resume()
        gate = nil
    }
    func pause() async {
        delay = nil
        await withCheckedContinuation { gate = $0 }
    }
    func externalChange(_ id: String = "", person: Bool = true) {
        if person { peopleRevision += 1 } else { petRevision += 1 }
        replace = id
    }
    func setOwner(_ id: String) {
        owner = id
        peopleRevision += 1
    }
    func empty(_ settled: Bool) {
        noFaces = settled
        peopleRevision += 1
    }
    func setConflict() {
        block = true
        peopleRevision += 1
    }
    func data(_ value: Any) throws -> Data { try JSONSerialization.data(withJSONObject: value) }
    func snapshot() throws -> Data {
        var people: [[String: Any]] = []
        for (i, id) in ["a", "b", "c", "d"].enumerated() where !noFaces {
            let photos = i == 0 ? ["p1", "p2", "p3"] : ["p2"]
            let faces = photos.map {
                ["id": (replace == id ? "new" : id) + $0, "asset": $0, "thumbnail": ""]
            }
            var person: [String: Any] = [
                "id": id, "owner": owner == id, "hidden": hidden.contains(id),
                "distinct_assets": photos.count, "different_from": [], "faces": faces,
            ]
            if id == "b" { person["suggested_name"] = "Alex" }
            if id == "a" { person["suggested_name"] = "Taylor" }
            if rejectedBeforeCut && ["a", "b"].contains(id) {
                person["different_from"] = [id == "a" ? "b" : "a"]
            }
            if separateCandidates && ["b", "c"].contains(id) {
                person["different_from"] = [id == "b" ? "c" : "b"]
            }
            person["label"] = named[id]
            people.append(person)
        }
        var pets: [[String: Any]] = []
        for (i, id) in ["cat", "kitten", "new", "dog"].enumerated() {
            let photos = i == 0 ? ["p4", "p5"] : ["p4"]
            var pet: [String: Any] = [
                "id": id, "species": id == "dog" ? "dog" : "cat", "sightings": photos.count,
                "photo_ids": photos, "incompatible_groups": [], "has_conflicting_sightings": false,
                "distinct_days": 1, "thumbnails": [], "members": [replace == id ? "other" : id],
                "predecessors": [],
            ]
            if separateCandidates && ["kitten", "new"].contains(id) {
                pet["incompatible_groups"] = [id == "kitten" ? "new" : "kitten"]
            }
            if id == "cat" {
                pet["suggested_groups"] = [
                    ["id": "kitten", "cosine": 0.4, "hint": "mutual_best", "basis": "appearance"],
                    ["id": "new", "cosine": 0.2, "basis": "appearance"],
                ]
            }
            pet["label"] = named[id]
            pets.append(pet)
        }
        let p: [String: Any] = [
            "revision": "p\(peopleRevision)", "sequence": peopleRevision,
            "undo_sequence": peopleRevision,
            "undo_action": hidden.contains("c") ? "hide" : "decision", "groups": people,
        ]
        var a: [String: Any] = [
            "revision": "a\(petRevision)", "sequence": petRevision,
            "schema_version": "animal-review-1", "hidden": Array(hidden), "ready": true,
            "groups": pets, "can_undo": true, "embedded": 2, "total": 4,
        ]
        if hidden.contains("new") { a["last_hidden"] = "new" }
        return try data(["people": p, "animals": a, "token": token, "no_faces_found": noFaces])
    }
    func failure(_ message: String) -> EngineFailure {
        .init(
            command: "review-change", status: 1, termination: .exit, diagnostics: message, log: nil)
    }
    func call(
        workspace: URL, arguments args: [String], onProgress: @escaping @Sendable (String) -> Void
    ) async throws -> Data {
        requests.append(args)
        switch args[0] {
        case "publication-status":
            return Data(
                #"{"publication_id":null,"dossier_available":false,"current_version":false}"#.utf8)
        case "pilot-status":
            let plan: [String: Any] = [
                "version": "atlas-feedback-dossier-4",
                "state": finished ? "complete" : "awaiting_face_review",
                "stage": finished ? "finished" : "face_review", "completed": [], "percent": 2,
            ]
            return try data([
                "available": true, "identity_review_ready": true, "resumable": false, "plan": plan,
                "no_faces_found": noFaces,
            ])
        case "review-snapshot":
            let value = try snapshot()
            if delay == .read { await pause() }
            if delay == .failRead {
                delay = nil
                throw failure("Read failed")
            }
            return value
        case "suggest-people":
            if delay == .ranking {
                await pause()
                throw failure("Delayed failure")
            }
            if args[3] != "p\(peopleRevision)" {
                races += 1
                throw failure("People changed")
            }
            let cuts = try JSONDecoder().decode([String].self, from: Data(args[5].utf8))
            let pair: [String: Any] = [
                "person_id": "b", "reference_face": cuts.contains("ap1") ? "ap3" : "ap1",
                "candidate_face": "bp2", "strong": cuts.isEmpty, "same_google_photos_name": true,
            ]
            let suggestion: Any =
                cuts.count > 1 ? NSNull() : (cuts.isEmpty ? "Taylor" : "Casey") as Any
            return try data([
                "suggested_name": suggestion,
                "revision": args[3], "person": args[1],
                "different_from": block ? ["c"] : (rejectedBeforeCut && cuts.isEmpty ? ["b"] : []),
                "suggestions": [pair], "ranked": [pair],
            ])
        case "review-change":
            let request =
                try JSONSerialization.jsonObject(with: Data(args[2].utf8)) as! [String: Any]
            let id = request["id"] as! String
            if let receipt = receipts[id] { return receipt }
            let person = (request["domain"] as! String) == "person"
            let body = request["body"] as! [String: Any]
            let revision = person ? "p\(peopleRevision)" : "a\(petRevision)"
            guard body["expected_revision"] as! String == revision else {
                throw failure("Review changed")
            }
            if delay == .failWrite {
                await pause()
                throw failure("Write failed")
            }
            let action = (person ? request["action"] : body["action"]) as! String
            if action == "visibility" || action == "hide" || action == "restore" {
                let ids = (person ? body["people"] : body["groups"]) as! [String]
                if action == "hide" || body["hidden"] as? Bool == true {
                    hidden.formUnion(ids)
                } else {
                    hidden.subtract(ids)
                }
            } else if action == "undo" {
                if person { hidden.remove("c") } else { named["cat"] = nil }
            } else if let key = body["keep"] as? String {
                named[key] = body["label"] as? String
            }
            if person { peopleRevision += 1 } else { petRevision += 1 }
            let reply = try data([
                "sequence": person ? peopleRevision : petRevision,
                "revision": person ? "p\(peopleRevision)" : "a\(petRevision)",
            ])
            receipts[id] = reply
            if delay == .reply { await pause() }
            if delay == .lostReply {
                delay = nil
                throw CocoaError(.fileReadUnknown)
            }
            return reply
        case "face-thumbnails":
            let ids = try JSONDecoder().decode([String: String].self, from: Data(args[2].utf8))
            precondition(ids.count <= 24)
            photoRequests += 1
            return try data(ids.mapValues { _ in "" })
        case "animal-review-thumbnails":
            let ids = try JSONDecoder().decode([[String: String]].self, from: Data(args[2].utf8))
            precondition(ids.count <= 3)
            petRequests += 1
            return try data(["thumbnails": ids.map { _ in "" }])
        case "run-pilot":
            guard args.suffix(2) == ["--expected-review", token] else {
                throw failure("review_changed")
            }
            finished = true
            return Data("{}".utf8)
        default: throw failure("Unexpected command")
        }
    }
}

@main struct Combined {
    @MainActor static func wait(_ condition: @MainActor () async -> Bool) async throws {
        let deadline = Date().addingTimeInterval(10)
        while !(await condition()) {
            precondition(Date() < deadline, "Review did not settle")
            try await Task.sleep(for: .milliseconds(8))
        }
    }
    @MainActor static func main() async throws {
        let root = URL(fileURLWithPath: "/fictional/combined-feedback")
        let suite = "feedback-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        func create(_ client: FeedbackEngine) -> AtlasModel {
            let model = AtlasModel(
                resources: root, loadArguments: false, pilotDefaults: defaults, client: client,
                modelSetup: ModelSetup(installer: nil, requirementError: nil))
            model.workspace = root
            model.modelDirectory = root
            return model
        }
        do {
            let client = FeedbackEngine()
            await client.rejectUntilCut()
            let model = create(client)
            await model.refresh()
            let a = model.catalog!.byID["person/a"]!
            model.openReview(a)
            let draft = model.draft!
            try await wait { !draft.ranking }
            precondition(draft.matches.likely.isEmpty)
            draft.toggleFace(a.faces[0])
            model.updateDraft()
            try await wait { !draft.ranking }
            let match = draft.matches.possible.first!
            draft.toggle(match)
            draft.dismiss(match)
            draft.toggleFace(a.faces[1])
            model.updateDraft()
            precondition(draft.ranking && !draft.canSave)
            draft.undoDismissal()
            try await wait { !draft.ranking }
            precondition(draft.canSave && draft.selected == [match] && draft.dismissed.isEmpty)
        }

        // The notice counts every successful hide, but Undo restores only the last one.
        for person in [true, false] {
            let client = FeedbackEngine()
            let model = create(client)
            await model.refresh()
            let first = model.catalog!.byID[person ? "person/b" : "animal/kitten"]!
            let last = model.catalog!.byID[person ? "person/c" : "animal/new"]!
            model.hide(first)
            model.hide(last)
            await model.reviewWriter?.value
            precondition(model.reviewNotice == "2 groups hidden.")
            precondition(model.inlineUndoTitle == "Undo last hide")
            model.undoReview(model.inlineUndo!)
            await model.reviewWriter?.value
            precondition(model.catalog!.hidden.map(\.id) == [first.id])
            precondition(last.sameSubject(as: model.catalog!.byID[last.id]))
        }

        for person in [true, false] {
            let client = FeedbackEngine()
            let model = create(client)
            await model.refresh()
            let a = model.catalog!.byID[person ? "person/a" : "animal/cat"]!
            let b = model.catalog!.byID[person ? "person/b" : "animal/kitten"]!
            let c = model.catalog!.byID[person ? "person/c" : "animal/new"]!
            await client.hold(.failWrite)
            model.hide(b)
            try await wait { await client.waiting }
            model.hide(c)
            await client.release()
            await model.reviewWriter?.value
            precondition(model.reviewFailure != nil && !model.reviewNotice.isEmpty)
            precondition(model.catalog!.byID[b.id] != nil && model.catalog!.byID[c.id] == nil)
            let undo = model.inlineUndo!
            precondition(undo.hide && undo.domain == a.domain)
            model.undoReview(undo)
            await model.reviewWriter?.value
            precondition(model.catalog!.byID[c.id] != nil)
            model.openReview(a)
            let draft = model.draft!
            try await wait { !draft.ranking }
            draft.toggle(b)
            draft.dismiss(b)
            precondition(draft.selected.isEmpty && draft.dismissed == [b])
            draft.undoDismissal()
            precondition(draft.selected == [b] && draft.dismissed.isEmpty)
            draft.dismiss(b)
            await client.externalChange(b.key, person: person)
            try await model.refreshPeople()
            try await wait { !draft.ranking }
            let replacement = model.catalog!.byID[b.id]!
            precondition(!b.sameSubject(as: replacement) && draft.changed)
            draft.changed = false
            draft.dismiss(replacement)
            precondition(draft.dismissed == [replacement])
            draft.undoDismissal()
            precondition(draft.selected.isEmpty && draft.dismissed.isEmpty)
            draft.toggle(b)
            draft.dismiss(b)
            precondition(draft.selected.isEmpty && draft.dismissed.isEmpty && draft.changed)
            precondition(!draft.canSave)
            model.cancelReview()
        }

        for person in [true, false] {
            let client = FeedbackEngine()
            let model = create(client)
            await client.markCandidatesDifferent()
            await model.refresh()
            let primary = model.catalog!.byID[person ? "person/a" : "animal/cat"]!
            let b = model.catalog!.byID[person ? "person/b" : "animal/kitten"]!
            let c = model.catalog!.byID[person ? "person/c" : "animal/new"]!
            precondition(!b.canMerge(with: c))
            for dismissFirst in [true, false] {
                model.openReview(primary)
                let draft = model.draft!
                try await wait { !draft.ranking }
                if dismissFirst { draft.dismiss(c) }
                draft.toggle(b)
                if !dismissFirst { draft.dismiss(c) }
                try await model.refreshPeople()
                try await wait { !draft.ranking }
                precondition(draft.canSave && draft.selected == [b] && draft.dismissed == [c])
                precondition(draft.body["dismissed"] as? [String] == [c.key])
                draft.undoDismissal()
                precondition(draft.dismissed.isEmpty && draft.selected == [b])
                model.cancelReview()
            }

            // One of two rapid hides is stale. Never hide its replacement,
            // and make the other successful hide individually undoable.
            await client.externalChange(b.key, person: person)
            model.hide(b)
            model.hide(c)
            await model.reviewWriter?.value
            let hidden = await client.hidden
            precondition(
                hidden == [c.key] && model.catalog!.hidden.count == 1
                    && c.sameSubject(as: model.catalog!.hidden.first))
            precondition(model.reviewNotice.contains("changed") && model.reviewFailure == nil)
            precondition(model.inlineUndo?.hide == true && model.pendingHides.isEmpty)
            precondition(model.inlineUndoTitle == "Undo hide")
            precondition(!b.sameSubject(as: model.catalog!.byID[b.id]))
        }

        for person in [true, false] {
            for fail in [true, false] {
                let client = FeedbackEngine()
                let model = create(client)
                await model.refreshPipelineStatus()
                precondition(model.showingFaceFeedback && !model.canFinishFaceReview)
                try await model.refreshPeople()
                let candidate = model.catalog!.byID[person ? "person/c" : "animal/new"]!
                let primary = model.catalog!.byID[person ? "person/a" : "animal/cat"]!
                await client.hold(fail ? .failWrite : .reply)
                model.hide(candidate)
                try await wait { await client.waiting }
                model.openReview(primary)
                let draft = model.draft!
                func present() -> Bool {
                    (draft.matches.others + draft.matches.possible).contains(candidate)
                }
                precondition(!present() && !model.canFinishFaceReview)
                await client.release()
                try await wait { !model.savingIgnores && !draft.ranking }
                precondition(fail == present())
                try await model.refreshPeople()
                try await wait { !draft.ranking }
                precondition(fail == present() && draft.rankingError == nil)
                let races = await client.races
                precondition(races == 0, "Ranking used a pre-hide revision")
                model.cancelReview()
                if fail {
                    precondition(model.reviewFailure != nil)
                } else {
                    let undo = model.inlineUndo!
                    precondition(undo.domain == primary.domain && undo.hide)
                    model.undoReview(undo)
                    await model.reviewWriter?.value
                    precondition(model.catalog!.byID[candidate.id] != nil)
                }
            }
        }

        let client = FeedbackEngine()
        let model = create(client)
        await model.refresh()
        func row(_ id: String) -> FeedbackIdentity { model.catalog!.byID[id]! }
        let a = row("person/a")
        let b = row("person/b")
        let c = row("person/c")
        let cat = row("animal/cat")
        let kitten = row("animal/kitten")
        let dog = row("animal/dog")
        precondition(model.catalog!.visible.prefix(2).map(\.id) == [a.id, cat.id])
        precondition(!cat.canMerge(with: dog) && !cat.canMerge(with: a) && b.matches("Alex"))
        model.openReview(cat, merging: [dog])
        precondition(model.draft == nil)
        model.openReview(cat)
        let pet = model.draft!
        precondition(pet.matches.likely == [kitten] && pet.matches.possible.map(\.key) == ["new"])
        precondition(!pet.showsOwner && !model.canFinishFaceReview)
        pet.toggle(kitten)
        precondition(pet.count == 2)
        pet.name = "  Milo "
        await client.hold(.failWrite)
        model.saveReview(pet)
        try await wait { await client.waiting }
        precondition(model.reviewBusy)
        await client.release()
        await model.reviewWriter?.value
        precondition(
            model.draft === pet && pet.name == "  Milo " && pet.selected == [kitten]
                && model.reviewFailure != nil)
        await client.externalChange(person: false)
        try await model.refreshPeople()
        precondition(pet.revision == "a1" && pet.canSave)
        await client.hold(.lostReply)
        model.saveReview(pet)
        await model.reviewWriter?.value
        let writes = await client.requests.filter { $0.first == "review-change" }
        precondition(writes.count == 3 && writes[1] == writes[2])
        let petUndo = model.inlineUndo!
        precondition(model.inlineUndoTitle == "Undo save")
        precondition(petUndo.domain == .animal && model.draft == nil && row(cat.id).label == "Milo")
        model.openReview(kitten, merging: [row(cat.id)])
        let inherited = model.draft!
        precondition(inherited.name == "Milo")
        inherited.toggle(row(cat.id))
        precondition(inherited.name == "")
        inherited.name = "New name"
        inherited.toggle(row(cat.id))
        precondition(inherited.name == "New name")
        inherited.name = ""
        precondition(inherited.name.isEmpty && inherited.body["label"] as? String == "")
        await client.externalChange("kitten", person: false)
        try await model.refreshPeople()
        precondition(inherited.invalid && !inherited.canSave)
        model.cancelReview()
        precondition(ReviewUndo(.animal, in: model.catalog!.snapshot) != petUndo)
        model.undoReview(petUndo)
        precondition(!model.reviewBusy)
        let currentPetUndo = ReviewUndo(.animal, in: model.catalog!.snapshot)!
        model.openReview(b)
        precondition(!model.draft!.showsOwner)
        model.cancelReview()
        model.openReview(a)
        let draft = model.draft!
        try await wait { !draft.ranking }
        precondition(draft.matches.likely == [b])
        precondition(draft.primary.suggestion == "Taylor")
        draft.toggle(b)
        draft.dismiss(c)
        draft.name = "Sam"
        for face in a.faces.prefix(2) {
            draft.toggleFace(face)
            model.updateDraft()
            precondition(!draft.canSave && draft.primary.suggestion == nil)
            try await wait { !draft.ranking }
            precondition(draft.primary.suggestion == (draft.separate.count == 1 ? "Casey" : nil))
            precondition(draft.name == "Sam")
            precondition(draft.selected == [b] && draft.dismissed == [c] && draft.canSave)
        }
        draft.toggleFace(a.faces[2])
        precondition(draft.separate.count == 2 && draft.count == 2)
        precondition(draft.matches.likely.isEmpty && draft.matches.possible == [b])
        await client.externalChange()
        try await model.refreshPeople()
        try await wait { !draft.ranking }
        precondition(
            draft.selected == [b] && draft.dismissed == [c] && draft.canSave && draft.owner)
        await client.setConflict()
        try await model.refreshPeople()
        try await wait { !draft.ranking }
        precondition(draft.changed && draft.dismissed.isEmpty && draft.selected == [b])
        model.cancelReview()
        model.openReview(a)
        let changed = model.draft!
        changed.name = "Draft"
        await client.externalChange("a")
        try await model.refreshPeople()
        precondition(changed.invalid && !changed.canSave)
        model.cancelReview()
        await client.hold(.ranking)
        model.openReview(row("person/a"))
        try await wait { await client.waiting }
        model.draft!.name = "Sam"
        model.saveReview(model.draft!)
        await model.reviewWriter?.value
        await client.release()
        try await Task.sleep(for: .milliseconds(30))
        precondition(
            model.draft == nil && model.reviewFailure == nil && model.inlineUndo?.domain == .person)
        precondition(ReviewUndo(.animal, in: model.catalog!.snapshot) == currentPetUndo)
        model.undoReview(currentPetUndo)
        await model.reviewWriter?.value
        precondition(row(cat.id).label == nil && row(a.id).label == "Sam")
        model.undoReview(currentPetUndo)
        precondition(!model.reviewBusy)
        await client.hold(.failRead)
        do {
            try await model.refreshPeople()
            preconditionFailure()
        } catch {}
        precondition(model.reloadRequired && !model.canFinishFaceReview)
        try await model.refreshPeople()
        precondition(model.canFinishFaceReview)
        await client.setOwner("")
        try await model.refreshPeople()
        precondition(!model.canFinishFaceReview)
        await client.empty(true)
        try await model.refreshPeople()
        precondition(model.canFinishFaceReview && model.continuesWithoutOwner)
        await client.empty(false)
        await client.setOwner("a")
        try await model.refreshPeople()
        let token = model.catalog!.snapshot.token
        model.showingReviewSummary = true
        await client.externalChange()
        precondition(model.finishFaceReview(expected: token))
        await model.runTask?.value
        precondition(
            model.showingReviewSummary && model.reviewFailure != nil && model.canFinishFaceReview)
        precondition(!model.finishFaceReview(expected: token))
        precondition(model.finishFaceReview(expected: model.catalog!.snapshot.token))
        await model.runTask?.value
        let runs = await client.requests.filter { $0.first == "run-pilot" }
        precondition(
            runs.count == 2 && runs[0].contains("--finish-identity-review")
                && !runs[0].contains("--analysis-assets"))
        precondition(!model.canReviewPeople && model.catalog == nil)
        await client.hold(.read)
        let stale = Task { try await model.refreshPeople() }
        try await wait { await client.waiting }
        model.workspace = root.appendingPathComponent("new")
        await client.release()
        try await stale.value
        precondition(model.catalog == nil && model.runVersion == nil)
        let quitClient = FeedbackEngine()
        let quitModel = create(quitClient)
        await quitModel.refresh()
        quitModel.hide(quitModel.catalog!.byID["person/c"]!)
        quitModel.hide(quitModel.catalog!.byID["animal/new"]!)
        await quitModel.shutdown()
        let durable = await quitClient.hidden
        precondition(durable == ["c", "new"])
        let reopened = create(quitClient)
        await reopened.refresh()
        precondition(reopened.catalog!.hidden.count == 2)
        let loader = ReviewThumbnails()
        await withTaskGroup(of: Void.self) { group in
            for i in 0..<60 {
                group.addTask {
                    let photo = ReviewPhoto(
                        domain: i < 52 ? .person : .animal, key: "\(i/2)", asset: "\(i/2)",
                        embedded: "")
                    _ = await loader.image(photo, workspace: root, client: client)
                }
            }
        }
        let photos = await client.photoRequests
        let pets = await client.petRequests
        precondition(photos == 2 && pets == 2)

        model.pilotPhase = .reconcile
        model.updatePilotProgress(
            "Looking at people together", count: 79, total: 79, reused: 2, failed: 1)
        precondition(
            model.pilotActivity == "Looking at people together · 79 of 79 · 2 reused · 1 failed")
        model.updatePilotProgress("dossier_enrichment", count: 8, total: 8, reused: 0, failed: 0)
        precondition(model.pilotPhaseFraction == 0)
        model.updatePilotProgress("Dossier follow-up", count: 1, total: 2, reused: 1, failed: 0)
        precondition(model.pilotActivity == "Analysing follow-up photos · 1 of 2 · 1 reused")
        model.updatePilotProgress(
            "Profile skipped for too few findings", count: 1, total: 1, reused: 0, failed: 0)
        precondition(model.pilotActivity == "Profile skipped for too few findings")
        precondition(model.pilotPhaseFraction == 0)
        precondition(
            PilotTimeLabel.text(
                phase: .finished, state: .pending, running: true, eta: nil, kind: nil)
                == "Checking the saved report…")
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
