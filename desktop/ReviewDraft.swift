import Combine
import Foundation

struct ReviewRanking: Decodable {
    struct Pair: Decodable {
        let personId: String
        let referenceFace: String
        let candidateFace: String
        let strong: Bool
        let sameGooglePhotosName: Bool
    }
    let person: String
    let revision: String
    let differentFrom: [String]
    let suggestedName: String?
    let suggestions: [Pair]
    let ranked: [Pair]
}

struct ReviewMatches {
    var likely: [FeedbackIdentity] = []
    var possible: [FeedbackIdentity] = []
    var others: [FeedbackIdentity] = []
    var pairs: [String: ReviewRanking.Pair] = [:]

    init(primary: FeedbackIdentity, rows: [FeedbackIdentity], ranking: ReviewRanking?) {
        let eligible = rows.filter { primary.canMerge(with: $0) }
        var available = Dictionary(uniqueKeysWithValues: eligible.map { ($0.key, $0) })
        func take(_ key: String, strong: Bool) {
            guard let group = available.removeValue(forKey: key) else { return }
            if strong { likely.append(group) } else { possible.append(group) }
        }
        if case .animal(let a) = primary {
            for hint in a.suggestedGroups ?? [] { take(hint.id, strong: hint.hint != nil) }
        }
        if let ranking {
            for pair in ranking.suggestions {
                take(pair.personId, strong: pair.strong)
            }
            for pair in ranking.ranked {
                pairs[pair.personId] = pair
                if let row = available.removeValue(forKey: pair.personId) { others.append(row) }
            }
        }
        others += eligible.filter { available[$0.key] != nil }
    }
}

/// All changes stay here until a single checked write succeeds. The original
/// subject is immutable even when an engine refresh reuses the same group ID.
@MainActor final class ReviewDraft: ObservableObject, Identifiable {
    let id = UUID()
    let original: FeedbackIdentity
    @Published private(set) var primary: FeedbackIdentity
    @Published private(set) var selected: [FeedbackIdentity]
    @Published private(set) var dismissed: [FeedbackIdentity] = []
    @Published private(set) var separate: Set<String> = []
    @Published private(set) var matches: ReviewMatches
    @Published private(set) var ranking = false
    @Published private(set) var rankingError: String?
    @Published private(set) var invalid = false
    @Published var changed = false
    @Published private var editedName: String?
    @Published var owner: Bool
    @Published private(set) var showsOwner: Bool
    private var rankingTask: Task<Void, Never>?
    private var generation = ReviewRequestGate()
    private var candidates: [String: FeedbackIdentity] = [:]
    private var previouslySelected = Set<String>()
    private(set) var revision = ""

    init(_ row: FeedbackIdentity, merging: [FeedbackIdentity] = []) {
        original = row
        primary = row
        owner = row.isOwner
        showsOwner = row.domain == .person
        selected = merging
        matches = ReviewMatches(primary: row, rows: [], ranking: nil)
    }
    var inherited: Set<String> { Set(([primary] + selected).compactMap(\.label)) }
    var name: String {
        get { editedName ?? primary.label ?? (inherited.count == 1 ? inherited.first : nil) ?? "" }
        set { editedName = newValue }
    }
    var ambiguous: Bool { editedName == nil && inherited.count > 1 }
    var trimmed: String { name.trimmingCharacters(in: .whitespacesAndNewlines) }
    var includesOwner: Bool { selected.contains(where: \.isOwner) }
    var count: Int { selected.reduce(into: primary.photos) { $0.formUnion($1.photos) }.count }
    var canSave: Bool {
        !invalid && !changed && !ambiguous && trimmed.count <= 120
            && (separate.isEmpty || (!ranking && rankingError == nil))
            && (trimmed != (original.label ?? "") || original.isOwner != owner || !selected.isEmpty
                || !dismissed.isEmpty || !separate.isEmpty)
    }
    func contains(_ row: FeedbackIdentity) -> Bool { selected.contains { $0.id == row.id } }
    func compatible(_ row: FeedbackIdentity) -> Bool {
        primary.canMerge(with: row) && selected.allSatisfy { $0.canMerge(with: row) }
    }
    // A queued button action may outlive the snapshot which drew the card.
    private func currentCandidate(_ row: FeedbackIdentity) -> FeedbackIdentity? {
        guard !invalid, let current = candidates[row.id], row.sameSubject(as: current) else {
            changed = true
            return nil
        }
        return current
    }
    func toggle(_ row: FeedbackIdentity) {
        if let i = selected.firstIndex(where: { $0.id == row.id }) {
            guard row.sameSubject(as: selected[i]) else { return }
            selected.remove(at: i)
        } else if let current = currentCandidate(row), compatible(current),
            !dismissed.contains(where: { $0.id == current.id })
        {
            selected.append(current)
        }
    }
    func dismiss(_ row: FeedbackIdentity) {
        // A dismissal is about the primary subject. Other selections
        // may already be known to differ from the dismissed candidate.
        guard let current = currentCandidate(row), primary.canMerge(with: current),
            !dismissed.contains(where: { $0.id == current.id })
        else { return }
        if contains(current) {
            previouslySelected.insert(current.id)
            selected.removeAll { $0.id == current.id }
        }
        dismissed.append(current)
    }
    func undoDismissal() {
        guard let row = dismissed.popLast(), previouslySelected.remove(row.id) != nil else {
            return
        }
        // Until reranking completes, the old rejection may only involve
        // a face that was just removed. Rebuild validates the restored row
        // against retained faces before a save becomes possible.
        if (!separate.isEmpty && (ranking || rankingError != nil)) || compatible(row) {
            selected.append(row)
        } else {
            changed = true
        }
    }
    func toggleFace(_ face: Person.Face) {
        guard original.faces.contains(face) else { return }
        if separate.contains(face.id) {
            separate.remove(face.id)
        } else if separate.count + 1 < original.faces.count {
            separate.insert(face.id)
        }
    }
    func stopRanking() {
        generation.invalidate()
        rankingTask?.cancel()
        rankingTask = nil
        ranking = false
    }
    func reload(
        _ catalog: ReviewCatalog, pending: Set<String>, workspace: URL, client: any EngineCalling
    ) {
        stopRanking()
        let current = catalog.byID[original.id]
        guard let current, original.sameSubject(as: current), !pending.contains(original.id) else {
            invalid = true
            return
        }
        guard !invalid else { return }
        revision = catalog.snapshot.revision(original.domain)
        showsOwner = original.domain == .person && (original.isOwner || catalog.owner == nil)
        if !showsOwner && owner {
            owner = false
            changed = true
        }
        let rows = catalog.visible.filter {
            $0.domain == current.domain && !pending.contains($0.id)
        }
        let byID = catalog.byID
        func revalidate(_ inputs: [FeedbackIdentity]) -> [FeedbackIdentity] {
            inputs.compactMap { row in
                guard row.sameSubject(as: byID[row.id]), !pending.contains(row.id) else {
                    changed = true
                    return nil
                }
                return byID[row.id]
            }
        }
        selected = revalidate(selected)
        dismissed = revalidate(dismissed)
        previouslySelected.formIntersection(dismissed.map(\.id))
        rankingError = nil
        guard case .person(var person) = current else {
            primary = current
            rebuild(rows, ranking: nil)
            return
        }
        person.faces.removeAll { separate.contains($0.id) }
        if !separate.isEmpty { person.suggestedName = nil }
        person.distinctAssets = Set(person.faces.map(\.asset)).count
        primary = .person(person)
        if separate.isEmpty {
            rebuild(rows, ranking: nil)
        } else {
            candidates = [:]
            matches = ReviewMatches(primary: primary, rows: [], ranking: nil)
        }
        ranking = true
        guard pending.isEmpty else { return }
        let request = generation.begin()
        let cuts = separate.sorted()
        let expected = revision
        let key = original.key
        rankingTask = Task { [weak self] in
            do {
                let json = try JSONEncoder().encode(cuts)
                let data = try await client.call(
                    workspace: workspace,
                    arguments: [
                        "suggest-people", key, "--expected-revision", expected, "--separate",
                        String(decoding: json, as: UTF8.self),
                    ])
                let result = try await Task.detached {
                    let decoder = JSONDecoder()
                    decoder.keyDecodingStrategy = .convertFromSnakeCase
                    return try decoder.decode(ReviewRanking.self, from: data)
                }.value
                guard let self, self.generation.accepts(request), !Task.isCancelled else { return }
                guard result.revision == expected, result.person == key else {
                    throw CocoaError(.fileReadCorruptFile)
                }
                person.differentFrom = result.differentFrom
                person.suggestedName = result.suggestedName
                self.primary = .person(person)
                self.rebuild(rows, ranking: result)
                self.ranking = false
            } catch {
                guard let self, self.generation.accepts(request), !Task.isCancelled else { return }
                self.ranking = false
                self.rankingError = error.localizedDescription
            }
        }
    }
    private func rebuild(_ rows: [FeedbackIdentity], ranking: ReviewRanking?) {
        // A cut can remove a rejection edge. Wait for evidence on the
        // retained faces before judging any provisional selections.
        var adjusted = rows
        if let ranking {
            let blocked = Set(ranking.differentFrom)
            adjusted = rows.compactMap { row in
                guard case .person(var p) = row, !blocked.contains(row.key) else { return nil }
                p.differentFrom.removeAll { $0 == primary.key }
                return .person(p)
            }
        }
        matches = ReviewMatches(primary: primary, rows: adjusted, ranking: ranking)
        candidates = Dictionary(uniqueKeysWithValues: adjusted.map { ($0.id, $0) })
        let previous = selected.count + dismissed.count
        var kept: [FeedbackIdentity] = []
        for item in selected {
            if let row = candidates[item.id], primary.canMerge(with: row),
                kept.allSatisfy({ $0.canMerge(with: row) })
            {
                kept.append(row)
            }
        }
        selected = kept
        dismissed = dismissed.compactMap { candidates[$0.id] }.filter { primary.canMerge(with: $0) }
        if selected.count + dismissed.count != previous {
            previouslySelected.formIntersection(dismissed.map(\.id))
            changed = true
        }
    }
    var body: [String: Any] {
        var result: [String: Any] = [
            "keep": original.key, "dismissed": dismissed.map(\.key).sorted(),
            "expected_revision": revision,
        ]
        let others = selected.map(\.key).sorted()
        if editedName != nil { result["label"] = trimmed }
        if original.domain == .person {
            result["remove"] = others
            result["separate"] = separate.sorted()
            if editedName != nil && trimmed.isEmpty { result["clear_label"] = true }
            if owner != original.isOwner { result["owner"] = owner }
        } else {
            result["action"] = "review"
            result["merging"] = others
        }
        return result
    }
}
