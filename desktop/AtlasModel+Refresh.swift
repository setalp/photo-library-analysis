import Foundation

extension AtlasModel {
    /// Refreshes run one at a time. A request that arrives mid-refresh is kept:
    /// the running refresh repeats once more, so a final refresh is never lost.
    func refresh() async {
        guard !refreshing else {
            refreshQueued = true
            return
        }
        refreshing = true
        defer { refreshing = false }
        repeat {
            refreshQueued = false
            await refreshOnce()
        } while refreshQueued && !isShuttingDown
    }
    private func refreshOnce() async {
        do {
            await refreshPipelineStatus()
            guard !hasFreshPipeline || pilotState == .awaitingFaceReview else { return }
            if let data = try? await call(["status"]),
                let state = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
            {
                excluded = Set(state["excluded_ids"] as? [String] ?? [])
            }
            try await refreshPeople()
            if hasCombinedFeedback { try await refreshAnimals() }
        } catch { self.error = error.localizedDescription }
    }
    func refreshPeople() async throws {
        let request = peopleRequests.begin()
        let source = workspace
        let exclusions = excluded
        let previousPeople = people
        let ignoring = optimisticIgnores
        let data: Data
        do { data = try await call(["people"]) } catch {
            guard peopleRequests.accepts(request), source == workspace else { return }
            guard IdentityReviewAvailability.isWaiting(error.localizedDescription) else {
                throw error
            }
            faceReviewPending = true
            if IdentityReviewAvailability.isWaiting(self.error) { self.error = nil }
            return
        }
        let loaded = try await Task.detached {
            let people = try ReviewData.people(data, excluding: exclusions).filter {
                !ignoring.contains($0.id)
            }
            let changed = people != previousPeople
            return (people, changed)
        }.value
        guard peopleRequests.accepts(request), source == workspace else { return }
        faceReviewPending = false
        if IdentityReviewAvailability.isWaiting(error) { error = nil }
        if loaded.1 { people = loaded.0 }
        if let current = personToEdit {
            personToEdit = loaded.0.first(where: { $0.id == current.id })
        }
    }
}
