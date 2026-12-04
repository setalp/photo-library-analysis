import Foundation

extension AtlasModel {
    func identityEdit(
        _ arguments: [String], notice: String, dismissReview: Bool = true,
        promoting person: String? = nil
    ) {
        guard canReviewPeople, !savingIgnores else { return }
        reviewBusy = true
        error = nil
        peopleRequests.invalidate()
        Task {
            defer { reviewBusy = false }
            do {
                _ = try await call(arguments)
                // The edit is durable. Refresh only the small people view before
                // returning control; derived profile work is independent.
                if dismissReview { personToEdit = nil }
                reviewNotice = notice
                if let person { faceReview.recentPerson = person }
                do { try await refreshPeople() } catch {
                    self.error =
                        "Change saved, but the people list could not refresh: \(error.localizedDescription)"
                }
            } catch { self.error = error.localizedDescription }
        }
    }
    func identityFeedback(
        _ action: String, body: [String: Any], notice: String, dismissReview: Bool = true,
        promoting person: String? = nil
    ) {
        do {
            let data = try JSONSerialization.data(withJSONObject: body)
            identityEdit(
                ["feedback", action, "--json", String(decoding: data, as: UTF8.self)],
                notice: notice, dismissReview: dismissReview, promoting: person)
        } catch { self.error = error.localizedDescription }
    }
    func editIdentity(_ action: String, _ body: [String: Any], dismissReview: Bool = true) {
        identityFeedback(
            action, body: body, notice: "Identity change saved. You can undo this change.",
            dismissReview: dismissReview)
    }
    func hidePerson(_ person: Person) {
        guard canReviewPeople, let workspace,
            let current = people.first(where: { $0.id == person.id })
        else { return }
        error = nil
        peopleRequests.invalidate()
        optimisticIgnores.insert(current.id)
        pendingIgnores.append(current)
        if personToEdit?.id == current.id { personToEdit = nil }
        showPeopleAfterIgnore(people.filter { $0.id != current.id })
        if !savingIgnores {
            savingIgnores = true
            reviewNotice = "Saving ignored groups…"
            Task { await saveIgnores(in: workspace) }
        }
    }

    func showPeopleAfterIgnore(_ visible: [Person]) {
        people = visible
    }

    func saveIgnores(in source: URL) async {
        var saved = 0
        var failure: String?
        while workspace == source, !pendingIgnores.isEmpty {
            try? await Task.sleep(for: .milliseconds(80))
            guard workspace == source else { return }
            let batch = pendingIgnores
            pendingIgnores.removeAll()
            let ids = batch.map(\.id)
            do {
                let body: [String: Any] = ids.count == 1 ? ["person": ids[0]] : ["people": ids]
                let data = try JSONSerialization.data(withJSONObject: body)
                _ = try await call([
                    "feedback", "hide", "--json", String(decoding: data, as: UTF8.self),
                ])
                saved += ids.count
            } catch {
                guard workspace == source else { return }
                peopleRequests.invalidate()
                let visible = Set(people.map(\.id))
                showPeopleAfterIgnore(people + batch.filter { !visible.contains($0.id) })
                failure = error.localizedDescription
            }
            guard workspace == source else { return }
            optimisticIgnores.subtract(ids)
        }
        guard workspace == source else { return }
        savingIgnores = false
        if let failure {
            error = "Couldn’t save some ignored groups. They’re back in the list. \(failure)"
            reviewNotice = ""
            // A failed batch can reflect a group changed by another window.
            try? await refreshPeople()
        } else {
            reviewNotice =
                saved == 1
                ? "Group ignored. You can undo this."
                : "\(saved) groups ignored. You can undo each one."
        }
    }
    func undo() { identityEdit(["undo"], notice: "Last change undone.") }
    func openPersonReview(_ person: Person, merging others: Set<String> = []) {
        error = nil
        preselectedMergeGroups = others
        personToEdit = person
    }
    func mergeCandidates(for person: String) async throws -> MergeSuggestionResponse {
        try decoder.decode(
            MergeSuggestionResponse.self, from: await call(["suggest-people", person]))
    }
    func savePersonReview(keep: String, merging others: Set<String>, name: String, owner: Bool) {
        identityFeedback(
            "review_person",
            body: [
                "keep": keep, "remove": others.sorted(),
                "label": name.trimmingCharacters(in: .whitespacesAndNewlines), "owner": owner,
            ],
            notice: others.isEmpty ? "Changes saved." : "Merged \(others.count + 1) groups.",
            promoting: keep
        )
    }
}
