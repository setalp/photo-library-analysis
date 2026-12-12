import Foundation

/// Refresh derived output independently of People edits. This never loads a
/// replacement into the displayed report and never starts inference or maps.
@MainActor final class DossierRefresh {
    struct Outcome {
        let publicationID: String?
        let message: String?
    }
    private struct Status: Decodable {
        let publicationId: String?
        let refreshNeeded: Bool?
        let refreshRevision: String?
    }
    private struct Attempt: Equatable {
        let workspace: URL
        let publication: String?
        let revision: String?
    }
    private static var checking = Set<URL>()
    private var attempted: Attempt?
    private var failure: String?

    func check(workspace: URL, client: any EngineCalling, retry: Bool = false) async throws
        -> Outcome?
    {
        let key = workspace.standardizedFileURL
        guard Self.checking.insert(key).inserted else { return nil }
        defer { Self.checking.remove(key) }
        func status() async throws -> Status {
            let data = try await client.call(
                workspace: workspace, arguments: ["publication-status"])
            return try DossierContract.decoder().decode(Status.self, from: data)
        }
        let saved = try await status()
        try Task.checkCancellation()
        guard saved.refreshNeeded == true else {
            attempted = nil
            failure = nil
            return Outcome(publicationID: saved.publicationId, message: nil)
        }
        let attempt = Attempt(
            workspace: key,
            publication: saved.refreshRevision == nil ? saved.publicationId : nil,
            revision: saved.refreshRevision)
        guard retry || attempted != attempt else {
            return Outcome(publicationID: saved.publicationId, message: failure)
        }
        attempted = attempt
        do {
            // No reconcile, model, asset-preparation, or map-work command here.
            _ = try await client.call(workspace: workspace, arguments: ["export-dossier"])
            let updated = try await status()
            failure =
                updated.refreshNeeded == true
                ? "Your edits are saved. The report is still waiting to update. Use Refresh to retry."
                : nil
            return Outcome(publicationID: updated.publicationId, message: failure)
        } catch {
            // Busy writers and failed exports retain both the old report and
            // dirty receipt. Polling will not retry this same edit revision.
            failure =
                "Your edits are saved. The report could not update: \(error.localizedDescription) Use Refresh to retry."
            return Outcome(publicationID: saved.publicationId, message: failure)
        }
    }
}

struct DossierPublication: Decodable, Sendable {
    static let wholeLibraryFocus = "library-atlas:whole-library"
    let presentationVersion: String?
    struct Manifest: Decodable, Sendable {
        let schemaVersion: String
        let publicationId: String
        let basisHash: String
        let readerFile: String
        let snapshotFile: String
    }
    struct Summary: Decodable, Sendable {
        let text: String
        let predictionIds: [String]
        let subjects: [DossierSubject]
    }
    struct Narrative: Decodable, Sendable {
        let paragraphs: [String]
    }
    struct Lineage: Decodable, Sendable {
        let predecessors: [DossierSubject]
        let successors: [DossierSubject]
        let reason: String
    }
    struct Snapshot: Decodable, Sendable {
        struct Scope: Decodable, Sendable {
            enum Status: String, Decodable, Sendable {
                case ready
                case ownerRequired = "owner_required"
                case ambiguousOwner = "ambiguous_owner"
            }
            let version: String
            let owner: DossierSubject?
            let namedSubjectIds: [String]
            let status: Status
        }
        struct Geography: Decodable, Sendable {
            struct Site: Decodable, Sendable {
                let subject: DossierSubject
                let displayLabel: String?
                let sourceIds: [String]
            }
            let sites: [Site]
        }
        let schemaVersion: String
        let basisHash: String
        let entities: [DossierEntity]
        let predictions: [DossierPrediction]
        let summary: [Summary]
        let providers: [String: DossierProvider]
        let identityLineage: [Lineage]
        let maps: [DossierMapCard]
        let animals: [DossierAnimalCard]?
        let geography: Geography?
        let scope: Scope?
        let narrative: Narrative?
    }
    let manifest: Manifest
    let dossier: Snapshot
    let reader: String

    static func load(workspace: URL, client: any EngineCalling, id: String? = nil) async throws
        -> Self
    {
        var arguments = ["published-dossier", "--presentation"]
        if let id { arguments += ["--publication-id", id] }
        let data = try await client.call(workspace: workspace, arguments: arguments)
        let publication = try DossierContract.decoder().decode(Self.self, from: data)
        guard publication.presentationVersion == "dossier-presentation-v1" else {
            throw DecodingError.dataCorrupted(
                .init(codingPath: [], debugDescription: "Unsupported dossier presentation version"))
        }
        try DossierContract.requireVersion(publication.manifest.schemaVersion)
        try DossierContract.requireVersion(publication.dossier.schemaVersion)
        if let scope = publication.dossier.scope, scope.version != "owner-named-dossier-v1" {
            throw DecodingError.dataCorrupted(
                .init(codingPath: [], debugDescription: "Unsupported dossier scope version"))
        }
        guard publication.manifest.basisHash == publication.dossier.basisHash else {
            throw CocoaError(.fileReadCorruptFile)
        }
        return publication
    }

    func mapTitle(siteID: String) -> String {
        dossier.entities.first { $0.id == siteID }?.displayLabel
            ?? dossier.geography?.sites.first { $0.subject.id == siteID }?.displayLabel
            ?? "Location"
    }

    var people: [DossierEntity] {
        dossier.entities.filter {
            ($0.subject.kind == .person || $0.subject.kind == .documentSubject)
                && includes($0.subject)
        }
        .sorted {
            if $0.owner != $1.owner { return $0.owner }
            if $0.distinctDays != $1.distinctDays { return $0.distinctDays > $1.distinctDays }
            return $0.id < $1.id
        }
    }
    var owner: DossierEntity? {
        let owners = dossier.entities.filter {
            $0.owner && ($0.subject.kind == .person || $0.subject.kind == .documentSubject)
        }
        guard owners.count == 1 else { return nil }
        if let scope = dossier.scope {
            guard scope.version == "owner-named-dossier-v1", scope.status == .ready,
                scope.owner == owners[0].subject
            else { return nil }
        }
        return owners[0]
    }
    var ownerNotice: String {
        if dossier.scope?.status == .ambiguousOwner
            || dossier.entities.filter(\.owner).count > 1
        {
            return "Choose one person as This is me in People to create your dossier."
        }
        return "Mark yourself as This is me in People to create your dossier."
    }
    func includes(_ subject: DossierSubject) -> Bool {
        guard [.person, .documentSubject, .animal].contains(subject.kind),
            let scope = dossier.scope
        else { return true }
        return subject == owner?.subject || scope.namedSubjectIds.contains(subject.id)
    }
    var animalCards: [DossierAnimalCard] {
        guard owner != nil, let scope = dossier.scope else { return [] }
        return (dossier.animals ?? []).filter { scope.namedSubjectIds.contains($0.subject.id) }
    }
    func focus(restoring id: String?) -> (id: String?, notice: String?) {
        guard let owner else { return (nil, ownerNotice) }
        return (owner.id, id == nil || id == owner.id ? nil : "Showing your dossier.")
    }
    func findings(for focus: String?, domain: String? = nil) -> [DossierPrediction] {
        guard let owner else { return [] }
        return dossier.predictions.filter { prediction in
            prediction.subjects.contains(owner.subject)
                && prediction.subjects.allSatisfy(includes)
                && (domain == nil || prediction.domain == domain)
        }
        .map { (prediction: $0, rank: findingRank($0)) }
        .sorted { left, right in
            if left.rank != right.rank {
                return right.rank.lexicographicallyPrecedes(left.rank)
            }
            return left.prediction.id < right.prediction.id
        }
        .map(\.prediction)
    }

    /// Presentation order only: saved conclusions, assessments and source links
    /// remain unchanged. Use one candidate's complete rank instead of combining
    /// the best properties of different alternatives into a stronger finding.
    private func findingRank(_ prediction: DossierPrediction) -> [Int] {
        prediction.candidates.filter {
            $0.leading && !$0.support.isEmpty
                && ($0.assessment == .supported || $0.assessment == .plausible)
        }.map { candidate in
            let specificity: Int
            switch candidate.predicate {
            case .unresolvedConnection: specificity = 0
            case .visits, .travelAttendance: specificity = 1
            default: specificity = 2
            }
            return [
                candidate.assessmentMethod == "participant_confirmed" ? 1 : 0,
                specificity, candidate.evidenceTier, candidate.netIndependentSupport,
                candidate.assessment == .supported ? 1 : 0,
            ]
        }.max { $0.lexicographicallyPrecedes($1) } ?? [-1, -1, -1, -1, -1]
    }

    /// Reorder existing cited sentences to match the findings shown below them.
    /// A sentence citing several findings follows its highest-ranked finding.
    func overviewSummary(for focus: String?) -> [Summary] {
        var positions: [String: Int] = [:]
        for (position, prediction) in findings(for: focus).enumerated() {
            positions[prediction.id] = min(positions[prediction.id] ?? position, position)
        }
        return dossier.summary.enumerated().filter { _, sentence in
            !sentence.predictionIds.isEmpty
                && sentence.predictionIds.allSatisfy { positions[$0] != nil }
        }.map { index, sentence in
            (
                index: index, sentence: sentence,
                rank: sentence.predictionIds.compactMap { positions[$0] }.min() ?? Int.max
            )
        }.sorted { left, right in
            if left.rank != right.rank { return left.rank < right.rank }
            let leftIDs = left.sentence.predictionIds.sorted()
            let rightIDs = right.sentence.predictionIds.sorted()
            if leftIDs != rightIDs { return leftIDs.lexicographicallyPrecedes(rightIDs) }
            return left.index < right.index
        }.map(\.sentence)
    }
    /// A single finding already carries its saved conclusion and place/date
    /// label. Add only named connections needed to identify who it concerns.
    /// Multi-finding prose and its citations remain exactly as published.
    func summaryText(_ sentence: Summary) -> String {
        guard sentence.predictionIds.count == 1,
            let finding = findings(for: owner?.id).first(where: {
                $0.id == sentence.predictionIds[0]
            }), !finding.wording.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return sentence.text }
        var seen = Set<String>()
        let names = finding.subjects.compactMap { subject -> String? in
            guard subject != owner?.subject,
                [.person, .documentSubject, .animal].contains(subject.kind),
                let entity = dossier.entities.first(where: { $0.subject == subject }),
                dossier.scope?.namedSubjectIds.contains(subject.id) ?? true,
                !entity.displayLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                !finding.wording.localizedCaseInsensitiveContains(entity.displayLabel),
                seen.insert(entity.displayLabel).inserted
            else { return nil }
            return entity.displayLabel
        }
        return names.isEmpty
            ? finding.wording : "\(names.joined(separator: ", ")): \(finding.wording)"
    }
    var ownerReport: String {
        guard owner != nil else { return ownerNotice }
        if dossier.scope != nil { return reader }
        // Older immutable readers contain several dossiers. Project their saved
        // owner findings without rewriting the historical Markdown artifact.
        let rows = findings(for: owner?.id).map { finding in
            let sources = finding.sourceExamples.map { "`\($0)`" }.joined(separator: ", ")
            let periods = [
                finding.period.effective.label.isEmpty
                    ? nil : "Effective: \(finding.period.effective.label)",
                finding.period.observed.label.isEmpty
                    ? nil : "Observed: \(finding.period.observed.label)",
            ].compactMap { $0 }.joined(separator: " · ")
            return [
                "## \(finding.subjects.map(label).joined(separator: " · "))",
                finding.wording, finding.detail, periods,
                "Prediction `\(finding.id)`; sources: \(sources).",
            ].filter { !$0.isEmpty }.joined(separator: "\n\n")
        }
        return (["# Your dossier"] + rows).joined(separator: "\n\n")
    }
    func label(_ subject: DossierSubject) -> String {
        if subject == owner?.subject { return "You" }
        return dossier.entities.first { $0.subject == subject }?.displayLabel ?? "Saved identity"
    }
}

struct DossierEvidenceResponse: Decodable, Sendable {
    struct Source: Decodable, Identifiable, Sendable {
        let id: String
        let captureDay: String?
    }
    struct Overlay: Decodable, Sendable { let excludedSources: [String] }
    let schemaVersion: String
    let publicationId: String
    let predictionId: String
    let basisHash: String
    let evidence: [DossierEvidence]
    let sources: [Source]
    let currentOverlay: Overlay
}

extension DossierPredicate {
    var label: String {
        switch self {
        case .parentOf: "Parent of"
        case .partnerOf: "Partner of"
        case .spouseOf: "Spouse of"
        case .siblingOf: "Sibling of"
        case .friendOf: "Friend of"
        case .colleagueOf: "Colleague of"
        case .unresolvedConnection: "Connection"
        default: rawValue.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}

extension DossierCandidateValue {
    var label: String? {
        switch kind {
        case .role: return nil
        case .date: return date?.label
        case .literal: return literal
        case .association:
            if status?.hasPrefix("owner_guess") == true { return "Guessed to be your documents" }
            return status?.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }
}
extension DossierCandidate {
    var methodLabel: String {
        if assessmentMethod == "participant_confirmed" { return "Confirmed by you" }
        if assessmentMethod.hasPrefix("participant") { return "Your correction" }
        if assessmentMethod.hasPrefix("hypothesis-comparison") { return "Local model assessment" }
        if assessmentMethod.hasPrefix("pair-scene") { return "Guess from photos of you together" }
        if assessmentMethod.hasPrefix("library-prior") {
            return "Rough guess from names and photo counts"
        }
        return "Source-based assessment"
    }
}
