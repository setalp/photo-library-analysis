import Foundation

struct DossierAnimalCard: Codable, Identifiable, Sendable {
    enum IdentityState: String, Codable, Sendable {
        case detectionOnly = "detection_only"
        case experimental, accepted
    }
    enum SceneStatus: String, Codable, Sendable { case physical, depicted, toy, unknown }
    struct Species: Codable, Sendable {
        let species: String
        let score: Double
    }
    struct Occurrence: Codable, Identifiable, Sendable {
        let observationId: String
        let sourceId: String
        let sceneStatus: SceneStatus
        let bbox: [Double]
        let thumbnail: String
        let detectorGeneration: String
        let sceneEvidenceIds: [String]
        let participantLink: Bool?
        let embeddingAvailable: Bool?
        var id: String { observationId }
        var identityNote: String? {
            if participantLink == true {
                return embeddingAvailable == false
                    ? "Grouped by you · appearance match unavailable" : "Grouped by you"
            }
            return embeddingAvailable == false ? "Appearance match unavailable" : nil
        }
    }
    struct Association: Codable, Sendable {
        let left: String
        let right: String
        let cosine: Double
        let reason: String
    }
    let subject: DossierSubject
    let displayLabel: String
    let speciesCandidates: [Species]
    let identityState: IdentityState
    let empiricalValidation: DossierCoverage
    let occurrences: [Occurrence]
    let firstDay: String?
    let lastDay: String?
    let uncertainAssociations: [Association]
    let predecessorRevisions: [String]
    let associatedPeople: [String]
    let associatedPlaces: [String]
    var id: String { subject.id }
    var identityLabel: String {
        switch identityState {
        case .detectionOnly: "Animal appearance"
        case .experimental:
            occurrences.count > 1 ? "Possible recurring animal" : "Animal appearance"
        case .accepted: "Recurring animal"
        }
    }
}
