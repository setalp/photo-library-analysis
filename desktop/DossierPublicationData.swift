import Foundation

/// Which report is the latest, and whether this app version can open it.
/// The report window uses it only to keep showing the latest report.
struct DossierPublicationStatus: Decodable, Sendable {
    let publicationId: String?
    let currentVersion: Bool

    static func load(workspace: URL, client: any EngineCalling) async throws -> Self {
        let data = try await client.call(workspace: workspace, arguments: ["publication-status"])
        return try DossierContract.decoder().decode(Self.self, from: data)
    }

    /// The engine's refusal of a report made by another app version.
    static func isOtherVersion(_ error: Error) -> Bool {
        let text = (error as? EngineFailure)?.diagnostics ?? error.localizedDescription
        return text.contains("other_version:")
            || error.localizedDescription.contains("other_version:")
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
            return
                "More than one person is marked as This is me, so this report has no owner. People can’t be changed after Continue: start a new run to create your dossier."
        }
        return
            "No one was marked as This is me, so this report has no owner. To get a dossier about you, start a new run with a larger sample that includes photos of you."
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
                specificity, candidate.evidenceTier, candidate.netIndependentSupport,
                candidate.assessment == .supported ? 1 : 0,
            ]
        }.max { $0.lexicographicallyPrecedes($1) } ?? [-1, -1, -1, -1]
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
    /// The saved reader text. Every report this build reads carries its owner
    /// scope; reports from older builds are refused before they get here.
    var ownerReport: String {
        guard owner != nil, dossier.scope != nil else { return ownerNotice }
        return reader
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
        if assessmentMethod.hasPrefix("hypothesis-comparison") { return "Local model assessment" }
        if assessmentMethod.hasPrefix("pair-scene") { return "Guess from photos of you together" }
        if assessmentMethod.hasPrefix("library-prior") {
            return "Rough guess from names and photo counts"
        }
        return "Source-based assessment"
    }
}
