import Foundation

extension AtlasModel {
    func openAnimalReview(_ group: AnimalReviewGroup, merging others: Set<String> = []) {
        animalReview.error = nil
        preselectedAnimalMergeGroups = others
        animalToEdit = group
    }
    func openFeedbackMerge(_ groups: [FeedbackIdentity]) {
        guard groups.count >= 2,
            groups.allSatisfy({ first in groups.allSatisfy { first.canMerge(with: $0) } })
        else { return }
        let people = groups.compactMap {
            if case .person(let person) = $0 { return person }
            return nil as Person?
        }
        if let primary = ReviewData.mainGroup(in: people) {
            openPersonReview(primary, merging: Set(people.map(\.id)).subtracting([primary.id]))
        } else {
            let animals = groups.compactMap {
                if case .animal(let animal) = $0 { return animal }
                return nil as AnimalReviewGroup?
            }
            .sorted {
                if ($0.label != nil) != ($1.label != nil) { return $0.label != nil }
                if $0.sightings != $1.sightings { return $0.sightings > $1.sightings }
                return $0.id < $1.id
            }
            if let primary = animals.first {
                openAnimalReview(primary, merging: Set(animals.map(\.id)).subtracting([primary.id]))
            }
        }
    }

    func refreshAnimals() async throws {
        guard hasCombinedFeedback, let source = workspace else { return }
        let request = animalRequests.begin()
        animalReview.loading = true
        defer {
            if source == workspace && animalRequests.accepts(request) {
                animalReview.loading = false
            }
        }
        do {
            let data = try await client.call(workspace: source, arguments: ["animal-review"])
            let snapshot = try await decodeAnimalReview(data)
            guard snapshot.schemaVersion == "animal-review-1" else {
                throw NSError(
                    domain: "AtlasAnimalReview", code: 1,
                    userInfo: [
                        NSLocalizedDescriptionKey:
                            "This animal feedback snapshot is incompatible with the app."
                    ])
            }
            guard source == workspace, animalRequests.accepts(request), !Task.isCancelled else {
                return
            }
            adoptAnimalReview(snapshot)
        } catch {
            guard source == workspace, animalRequests.accepts(request), !Task.isCancelled else {
                return
            }
            animalReview.error = error.localizedDescription
            throw error
        }
    }
    private func decodeAnimalReview(_ data: Data) async throws -> AnimalReviewSnapshot {
        try await Task.detached {
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            return try decoder.decode(AnimalReviewSnapshot.self, from: data)
        }.value
    }

    private func adoptAnimalReview(_ snapshot: AnimalReviewSnapshot) {
        if animalReview.snapshot != snapshot { animalReview.snapshot = snapshot }
        if animalReview.error != nil { animalReview.error = nil }
        if let current = animalToEdit {
            let refreshed = snapshot.groups.first { $0.id == current.id }
            if current != refreshed { animalToEdit = refreshed }
        }
    }

    func loadAnimalThumbnails(_ sources: [AnimalThumbnailSource]) async -> [String] {
        guard let source = workspace else { return [] }
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        guard let request = try? encoder.encode(sources) else { return [] }
        guard
            let data = try? await client.call(
                workspace: source,
                arguments: [
                    "animal-review-thumbnails", "--json", String(decoding: request, as: UTF8.self),
                ]
            ), source == workspace, !Task.isCancelled,
            let response = try? decoder.decode([String: [String]].self, from: data)
        else { return [] }
        return response["thumbnails"] ?? []
    }

    func saveAnimalReview(keep: String, merging others: Set<String>, name: String) {
        saveAnimalFeedback([
            "action": "edit", "keep": keep, "merging": others.sorted(),
            "label": name.trimmingCharacters(in: .whitespacesAndNewlines),
        ])
    }
    /// One explicit tap on a proactive hint; undoable like any other animal edit.
    func mergeLikelyAnimal(_ group: AnimalReviewGroup, with match: AnimalReviewGroup) {
        guard group.species == match.species, group.id != match.id else { return }
        let plan = AnimalReviewMatches.mergePlan(group, match)
        saveAnimalReview(keep: plan.keep.id, merging: [plan.merging.id], name: plan.name)
    }
    func undoAnimalFeedback() { saveAnimalFeedback(["action": "undo"]) }
    private func saveAnimalFeedback(_ body: [String: Any]) {
        guard canReviewPeople, animalReview.canSave, let source = workspace,
            let revision = animalReview.snapshot?.revision
        else { return }
        var body = body
        body["expected_revision"] = revision
        guard let data = try? JSONSerialization.data(withJSONObject: body, options: [.sortedKeys])
        else { return }
        reviewBusy = true
        animalReview.error = nil
        animalRequests.invalidate()
        Task {
            defer { reviewBusy = false }
            do {
                let response = try await client.call(
                    workspace: source,
                    arguments: ["animal-feedback", "--json", String(decoding: data, as: UTF8.self)])
                let snapshot = try? await decodeAnimalReview(response)
                guard source == workspace, !Task.isCancelled else { return }
                animalToEdit = nil
                animalReview.recentGroup = body["keep"] as? String
                reviewNotice = "Animal feedback saved."
                if let snapshot, snapshot.schemaVersion == "animal-review-1" {
                    adoptAnimalReview(snapshot)
                } else {
                    try await refreshAnimals()
                }
            } catch {
                guard source == workspace, !Task.isCancelled else { return }
                animalReview.error = error.localizedDescription
            }
        }
    }
}
