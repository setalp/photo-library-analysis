import Foundation

private struct ReviewReceipt: Decodable {
    let sequence: Int
    let revision: String
}

extension AtlasModel {
    func resetReview() {
        readingReview.invalidate()
        draft?.stopRanking()
        draft = nil
        catalog = nil
        people = []
        noFacesFound = false
        faceReviewPending = false
        showingReviewSummary = false
        reviewFailure = nil
        reviewNotice = ""
        inlineUndo = nil
        reloadRequired = false
        reviewBusy = false
        pendingHides.removeAll()
        hideQueue.removeAll()
        reviewWriter = nil
        thumbnails = ReviewThumbnails()
    }
    var canChangeReview: Bool {
        canReviewPeople && !analysisActive && !isShuttingDown && !reloadRequired
    }
    func openReview(_ row: FeedbackIdentity, merging: [FeedbackIdentity] = []) {
        guard canChangeReview, let catalog, draft == nil else { return }
        let targets = [row] + merging
        for (i, item) in targets.enumerated() {
            guard item.sameSubject(as: catalog.byID[item.id]), !pendingHides.contains(item.id),
                targets[..<i].allSatisfy({ $0.canMerge(with: item) })
            else {
                reviewFailure = "These groups changed. Check your selection again."
                return
            }
        }
        reviewFailure = nil
        draft = ReviewDraft(row, merging: merging)
        updateDraft()
    }
    func updateDraft() {
        guard let workspace, let catalog, !reloadRequired else { return }
        draft?.reload(catalog, pending: pendingHides, workspace: workspace, client: client)
    }
    func cancelReview() {
        guard !reviewBusy else { return }
        draft?.stopRanking()
        draft = nil
    }
    func saveReview(_ edit: ReviewDraft) {
        guard draft === edit, edit.canSave,
            edit.revision == catalog?.snapshot.revision(edit.original.domain)
        else { return }
        performReview(
            edit.original.domain, action: "review_person", body: edit.body,
            notice: edit.selected.isEmpty
                ? "Changes saved." : "Merged \(edit.selected.count+1) groups.", saving: edit)
    }
    func restore(_ group: FeedbackIdentity) {
        guard let snapshot = catalog?.snapshot,
            catalog?.hidden.contains(where: { group.sameSubject(as: $0) }) == true
        else { return }
        let body = visibility([group.key], domain: group.domain, hidden: false, snapshot: snapshot)
        performReview(group.domain, action: "restore", body: body, notice: "Group restored.")
    }
    func undoReview(_ undo: ReviewUndo) {
        guard let snapshot = catalog?.snapshot, undo == ReviewUndo(undo.domain, in: snapshot) else {
            reviewFailure = "That action is no longer the latest change."
            return
        }
        var body: [String: Any] = ["expected_revision": undo.revision]
        if undo.domain == .person {
            body["seq"] = snapshot.people.undoSequence
        } else if let key = snapshot.animals.lastHidden {
            body = visibility([key], domain: .animal, hidden: false, snapshot: snapshot)
        } else {
            body["action"] = "undo"
        }
        performReview(
            undo.domain, action: "undo", body: body,
            notice: undo.hide ? "Group restored." : "Change undone.")
    }
    private func performReview(
        _ domain: ReviewDomain, action: String, body: [String: Any], notice: String,
        saving: ReviewDraft? = nil
    ) {
        guard canChangeReview, !savingIgnores, let source = workspace, draft === saving else {
            return
        }
        readingReview.invalidate()
        reviewBusy = true
        reviewFailure = nil
        saving?.stopRanking()
        reviewWriter = Task {
            defer { if workspace == source { reviewBusy = false } }
            do {
                let receipt = try await sendReview(
                    domain, action: action, body: body, source: source)
                guard workspace == source else { return }
                if draft === saving { draft = nil }
                if showingReviewSummary { showingReviewSummary = false }
                await acknowledge(
                    receipt, domain: domain, notice: notice, offerUndo: saving != nil,
                    source: source)
            } catch {
                guard workspace == source else { return }
                try? await readReview()
                guard workspace == source else { return }
                reviewFailure = "Couldn’t save this change. \(error.localizedDescription)"
            }
        }
    }
    private func acknowledge(
        _ receipt: ReviewReceipt, domain: ReviewDomain, notice: String, offerUndo: Bool,
        hideCount: Int = 0, source: URL
    ) async {
        do {
            try await readReview()
            guard workspace == source, let snapshot = catalog?.snapshot else { return }
            guard receipt.revision == snapshot.revision(domain) else {
                reviewNotice = "Saved. Newer changes are also shown."
                inlineUndo = nil
                return
            }
            lastHideCount = hideCount
            reviewNotice = notice
            inlineUndo = offerUndo ? ReviewUndo(domain, in: snapshot) : nil
        } catch {
            guard source == workspace else { return }
            reviewFailure =
                "Saved, but the list couldn’t refresh. Reload to see the latest choices."
            inlineUndo = nil
        }
    }
    private func sendReview(
        _ domain: ReviewDomain, action: String, body: [String: Any], source: URL
    ) async throws -> ReviewReceipt {
        let payload: [String: Any] = [
            "id": UUID().uuidString, "domain": domain.rawValue,
            "action": domain == .person ? action : "animal", "body": body,
        ]
        let json = try JSONSerialization.data(withJSONObject: payload)
        let args = ["review-change", "--json", String(decoding: json, as: UTF8.self)]
        func send() async throws -> ReviewReceipt {
            let data = try await client.call(workspace: source, arguments: args)
            return try decoder.decode(ReviewReceipt.self, from: data)
        }
        do { return try await send() } catch {
            // The process may have committed before the reply was lost.
            // A repeated ID retrieves its receipt, including for Undo.
            if let failure = error as? EngineFailure, case .exit = failure.termination {
                throw error
            }
            return try await send()
        }
    }
    private func visibility(
        _ keys: [String], domain: ReviewDomain, hidden: Bool, snapshot: ReviewSnapshot
    ) -> [String: Any] {
        var body: [String: Any] = ["expected_revision": snapshot.revision(domain)]
        if domain == .person {
            body["people"] = keys
        } else {
            body["action"] = "visibility"
            body["groups"] = keys
            body["hidden"] = hidden
        }
        return body
    }
    func hide(_ row: FeedbackIdentity) {
        guard canChangeReview, !row.isNamed, draft == nil,
            row.sameSubject(as: catalog?.byID[row.id]),
            pendingHides.insert(row.id).inserted
        else { return }
        hideQueue.append(row)
        guard pendingHides.count == 1, let source = workspace else { return }
        // Further taps join this queue. They must not invalidate the first
        // batch's acknowledgement read while that read is in flight.
        readingReview.invalidate()
        reviewFailure = nil
        reviewWriter = Task {
            try? await Task.sleep(for: .milliseconds(65))
            await flushHides(source)
        }
    }
    private func flushHides(_ source: URL) async {
        while source == workspace, let first = hideQueue.first, catalog != nil {
            let batch = Array(hideQueue.prefix(while: { $0.domain == first.domain }).prefix(128))
            hideQueue.removeFirst(batch.count)
            do {
                try await sendHide(batch, domain: first.domain, source: source)
            } catch {
                guard source == workspace else { return }
                try? await readReview()
                guard source == workspace else { return }
                reviewFailure = "Couldn’t hide one or more groups. \(error.localizedDescription)"
            }
            guard source == workspace else { return }
            pendingHides.subtract(batch.map(\.id))
            updateDraft()
        }
    }
    private func sendHide(_ batch: [FeedbackIdentity], domain: ReviewDomain, source: URL)
        async throws
    {
        // Retry a stale snapshot once. Revalidate each original tap against
        // the snapshot used for that write, including on the retry.
        for attempt in 0...1 {
            guard source == workspace, let catalog else { return }
            let valid = batch.filter { $0.sameSubject(as: catalog.byID[$0.id]) }
            guard !valid.isEmpty else {
                reviewFailure = "The selected groups changed. Check them again before hiding."
                return
            }
            let body = visibility(
                valid.map(\.key), domain: domain, hidden: true, snapshot: catalog.snapshot)
            do {
                let receipt = try await sendReview(
                    domain, action: "hide", body: body, source: source)
                guard source == workspace else { return }
                var notice = valid.count == 1 ? "Group hidden." : "\(valid.count) groups hidden."
                if valid.count != batch.count {
                    notice += " Skipped \(batch.count - valid.count) because they changed."
                }
                await acknowledge(
                    receipt, domain: domain, notice: notice, offerUndo: true,
                    hideCount: valid.count, source: source)
                return
            } catch {
                guard attempt == 0, source == workspace,
                    error.localizedDescription.localizedCaseInsensitiveContains("changed")
                else { throw error }
                try await readReview()
            }
        }
    }
}
