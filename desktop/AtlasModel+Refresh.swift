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
            try await refreshPeople()
        } catch { self.error = error.localizedDescription }
    }
    func refreshPeople() async throws {
        guard !reviewBusy, !savingIgnores else { return }
        try await readReview()
    }
    func readReview() async throws {
        guard let source = workspace else { return }
        let request = readingReview.begin()
        do {
            let data = try await client.call(workspace: source, arguments: ["review-snapshot"])
            let loaded = try await Task.detached { try ReviewCatalog.load(data) }.value
            guard readingReview.accepts(request), workspace == source, !Task.isCancelled else {
                return
            }
            adoptReview(loaded)
        } catch {
            guard readingReview.accepts(request), workspace == source, !Task.isCancelled else {
                return
            }
            if IdentityReviewAvailability.isWaiting(error.localizedDescription) {
                faceReviewPending = true
                if IdentityReviewAvailability.isWaiting(self.error) { self.error = nil }
                return
            }
            reloadRequired = true
            draft?.stopRanking()
            reviewFailure = error.localizedDescription
            throw error
        }
    }
    func adoptReview(_ loaded: ReviewCatalog) {
        faceReviewPending = false
        if IdentityReviewAvailability.isWaiting(error) || error == reviewFailure { error = nil }
        if reloadRequired { reviewFailure = nil }
        reloadRequired = false
        if let inlineUndo, inlineUndo.revision != loaded.snapshot.revision(inlineUndo.domain) {
            self.inlineUndo = nil
            reviewNotice = ""
        }
        if showingReviewSummary && catalog?.snapshot.token != loaded.snapshot.token {
            reviewFailure = "Choices changed. Check the updated list before continuing."
        }
        if catalog?.snapshot.token != loaded.snapshot.token { catalog = loaded }
        let visible = loaded.snapshot.people.groups.filter { $0.hidden != true }
        if people != visible { people = visible }
        noFacesFound = loaded.snapshot.noFacesFound
        // Same saved revision can still mean different pending visibility.
        updateDraft()
    }
}
