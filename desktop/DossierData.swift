import Foundation

/// Saved dossier data is decoded independently of a resumable run plan.
enum DossierContract {
    static let version = "predictive-dossier-v1"
    static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }
    static func requireVersion(_ version: String) throws {
        guard version == Self.version else {
            throw DecodingError.dataCorrupted(
                .init(
                    codingPath: [],
                    debugDescription: "Unsupported saved dossier version: \(version)"))
        }
    }
}

struct DossierSubject: Codable, Hashable, Sendable {
    enum Kind: String, Codable, Sendable {
        case person, animal
        case documentSubject = "document_subject"
        case organization, place, episode
    }
    let kind: Kind
    let id: String
    let generation: String
    let membershipRevision: String?
    var semanticKey: String { "\(kind.rawValue)/\(id)/\(generation)" }
}

struct DossierDependency: Codable, Hashable, Sendable {
    enum Kind: String, Codable, Sendable {
        case observed, predicted, alias, membership, entity, policy
        case userCorrection = "user_correction"
    }
    let id: String
    let revision: String
    let kind: Kind
}

enum DossierBinding: String, Codable, Sendable {
    case ambiguous
    case proposedMultisignal = "proposed_multisignal"
    case sourceBound = "source_bound"
}

struct DossierDate: Codable, Equatable, Sendable {
    enum Precision: String, Codable, Sendable {
        case day, month, year
        case recurringWindow = "recurring_window"
        case unknown
    }
    struct MonthDay: Codable, Equatable, Sendable {
        let month: Int
        let day: Int
    }
    let precision: Precision
    let year: Int?
    let month: Int?
    let day: Int?
    let calendar: String?
    let literal: String?
    let sourceOffset: String?
    let start: MonthDay?
    let end: MonthDay?
    let wrapsYear: Bool?
    let conversionProvenance: String?

    var label: String {
        switch precision {
        case .day:
            guard let year, let month, let day else { return literal ?? "Unknown date" }
            return String(format: "%04d-%02d-%02d", year, month, day)
        case .month:
            guard let year, let month else { return literal ?? "Unknown month" }
            return String(format: "%04d-%02d", year, month)
        case .year: return year.map(String.init) ?? "Unknown year"
        case .recurringWindow:
            guard let start, let end else { return "Approximate recurring date" }
            let first = String(format: "%02d/%02d", start.month, start.day)
            let last = String(format: "%02d/%02d", end.month, end.day)
            return start == end ? first : "\(first)–\(last)"
        case .unknown: return literal ?? "Date unknown"
        }
    }
}

struct DossierPeriod: Codable, Equatable, Sendable {
    let start: DossierDate?
    let end: DossierDate?
    var label: String {
        if let start, let end { return start == end ? start.label : "\(start.label)–\(end.label)" }
        if let start { return "From \(start.label)" }
        if let end { return "Through \(end.label)" }
        return ""
    }
}
struct DossierSegment: Codable, Sendable {
    let id: String
    let observed: DossierPeriod
    let effective: DossierPeriod
    let evidenceIds: [String]
    let sourceIds: [String]
    let predecessors: [String]
}
struct DossierCoverage: Codable, Sendable {
    enum State: String, Codable, Sendable {
        case assessed, partial
        case notAssessed = "not_assessed"
        case noEvidence = "no_evidence"
        case unavailable
    }
    let state: State
    let reason: String
    let examinedSources: Int
}
struct DossierProvider: Codable, Sendable {
    enum Status: String, Codable, Sendable { case available, unavailable, partial }
    let status: Status
    let version: String?
    let reason: String?
}
struct DossierAlias: Codable, Sendable {
    let literal: String
    let normalized: String
    let evidenceIds: [String]
    let dependencies: [DossierDependency]
}
struct DossierEntity: Codable, Identifiable, Sendable {
    enum Origin: String, Codable, Sendable {
        case faceCluster = "face_cluster"
        case documentary
        case animalCluster = "animal_cluster"
        case animalObservation = "animal_observation"
        case geographic
        case sourceOrganization = "source_organization"
        case episode
    }
    let subject: DossierSubject
    let entityRevision: String
    let displayLabel: String
    let aliases: [DossierAlias]
    let origin: Origin
    let owner: Bool
    let sourceSubjectLinks: [DossierDependency]
    let thumbnailSource: String?
    let distinctDays: Int
    let coverage: [String: DossierCoverage]
    var id: String { subject.id }
    var initials: String {
        displayLabel.split(whereSeparator: \.isWhitespace).prefix(2).compactMap(\.first)
            .map(String.init).joined().uppercased()
    }
}
enum DossierPredicate: String, Codable, Sendable {
    case partnerOf = "partner_of"
    case spouseOf = "spouse_of"
    case parentOf = "parent_of"
    case siblingOf = "sibling_of"
    case relativeOf = "relative_of"
    case friendOf = "friend_of"
    case colleagueOf = "colleague_of"
    case schoolConnection = "school_connection"
    case caregiverOf = "caregiver_of"
    case householdConnection = "household_connection"
    case unresolvedConnection = "unresolved_connection"
    case sameSubjectAs = "same_subject_as"
    case livesAt = "lives_at"
    case worksAtSite = "works_at_site"
    case studiesAtSite = "studies_at_site"
    case visits
    case employedBy = "employed_by"
    case jobTitle = "job_title"
    case enrolledAt = "enrolled_at"
    case qualification
    case travelAttendance = "travel_attendance"
    case plannedTravel = "planned_travel"
    case birthdayWindow = "birthday_window"
    case dateOfBirth = "date_of_birth"
    case anniversaryWindow = "anniversary_window"
    case weddingDate = "wedding_date"
    case occasion
    case identityField = "identity_field"
    case householdAnimal = "household_animal"
    case animalAssociation = "animal_association"
}
struct DossierCandidateValue: Codable, Sendable {
    enum Kind: String, Codable, Sendable { case role, date, literal, association }
    let kind: Kind
    // The date and literal variants have different value types.
    let date: DossierDate?
    let literal: String?
    let field: String?
    let documentRole: String?
    let status: String?
    private enum CodingKeys: String, CodingKey { case kind, value, field, documentRole, status }
    init(from decoder: Decoder) throws {
        let row = try decoder.container(keyedBy: CodingKeys.self)
        kind = try row.decode(Kind.self, forKey: .kind)
        date = kind == .date ? try row.decode(DossierDate.self, forKey: .value) : nil
        literal = kind == .literal ? try row.decode(String.self, forKey: .value) : nil
        field = try row.decodeIfPresent(String.self, forKey: .field)
        documentRole = try row.decodeIfPresent(String.self, forKey: .documentRole)
        status = try row.decodeIfPresent(String.self, forKey: .status)
    }
    func encode(to encoder: Encoder) throws {
        var row = encoder.container(keyedBy: CodingKeys.self)
        try row.encode(kind, forKey: .kind)
        try row.encodeIfPresent(date, forKey: .value)
        try row.encodeIfPresent(literal, forKey: .value)
        try row.encodeIfPresent(field, forKey: .field)
        try row.encodeIfPresent(documentRole, forKey: .documentRole)
        try row.encodeIfPresent(status, forKey: .status)
    }
}
struct DossierCandidate: Codable, Identifiable, Sendable {
    enum Assessment: String, Codable, Sendable {
        case supported, plausible, unsupported, contradicted
    }
    let id: String
    let predicate: DossierPredicate
    let subject: DossierSubject
    let object: DossierSubject?
    let value: DossierCandidateValue
    let roleGroup: String
    let compatibleWith: [String]
    let support: [String]
    let opposition: [String]
    let binding: DossierBinding
    let assessment: Assessment
    let assessmentMethod: String
    let assessmentReason: String
    let evidenceTier: Int
    let netIndependentSupport: Int
    let leading: Bool
}
struct DossierDerivation: Codable, Sendable {
    let inputHash: String
    let dependencies: [DossierDependency]
    let policyVersion: String
    let modelVersion: String
    let promptVersion: String
}
struct DossierPrediction: Codable, Identifiable, Sendable {
    let id: String
    let revision: String
    let domain: String
    let semanticSlot: String
    let subjects: [DossierSubject]
    let period: DossierSegment
    let candidates: [DossierCandidate]
    let derivation: DossierDerivation
    let wording: String
    let detail: String
    let sourceExamples: [String]
}
struct DossierSourceRegion: Codable, Sendable {
    let sourceId: String
    let regionId: String?
    let bbox: [Double]?
    let utf8Span: [Int]?
}
struct DossierEvidenceFeature: Codable, Sendable {
    enum Kind: String, Codable, Sendable {
        case personAppearance = "person_appearance"
        case statement, context
        case userAssertion = "user_assertion"
        case literalField = "literal_field"
        case date
        case sourceText = "source_text"
    }
    let kind: Kind
    let predicate: DossierPredicate?
    let subject: DossierSubject?
    let object: DossierSubject?
    let subjects: [DossierSubject]?
    let speaker: DossierSubject?
    let polarity: String?
    let literal: String?
    let feature: String?
    let field: String?
    let normalized: String?
    let documentRole: String?
    let value: DossierDate?
    let role: String?
    let sourceKind: String?
    let correctionId: String?
    let assertion: DossierCandidateValue?
    let description: String?
    let clothing: String?
    let action: String?
    let expression: String?
    let interaction: String?
    let withSubject: DossierSubject?
    let scene: String?

    var appearanceDescription: String? {
        guard kind == .personAppearance else { return nil }
        return [description, clothing, action, expression, interaction, scene]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }
}
struct DossierEvidence: Codable, Identifiable, Sendable {
    enum Transcription: String, Codable, Sendable {
        case notApplicable = "not_applicable"
        case literalSource = "literal_source"
        case supportedOcr = "supported_ocr"
        case uncertainOcr = "uncertain_ocr"
    }
    let id: String
    let feature: DossierEvidenceFeature
    let producerVersion: String
    let sources: [DossierSourceRegion]
    let rootSources: [String]
    let copyUnits: [String]
    let episodeUnits: [String]
    let dependencies: [DossierDependency]
    let binding: DossierBinding
    let transcription: Transcription
    let observed: DossierPeriod
}
