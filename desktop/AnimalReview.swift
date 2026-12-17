import Foundation

struct AnimalReviewSnapshot: Decodable, Equatable, Sendable {
    let schemaVersion: String
    let revision: String
    let ready: Bool
    let reason: String?
    let canUndo: Bool
    let embedded: Int
    let total: Int
    let groups: [AnimalReviewGroup]
    let hidden: Set<String>
    let lastHidden: String?
    let sequence: Int
}
struct AnimalThumbnailSource: Codable, Hashable, Sendable {
    let sourceId: String
    let observationId: String
}

struct AnimalReviewGroup: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let label: String?
    let species: String
    let sightings: Int
    let photoIds: Set<String>
    let incompatibleGroups: Set<String>
    let hasConflictingSightings: Bool
    let distinctDays: Int
    let thumbnails: [String]
    let members: [String]
    let predecessors: [String]
    var suggestedGroups: [AnimalReviewSuggestion]? = nil
    var groupingBasis: String? = nil
    var thumbnailSources: [AnimalThumbnailSource]? = nil
    var displayName: String { label?.isEmpty == false ? label! : "Unnamed \(species)" }
}
struct AnimalReviewSuggestion: Decodable, Equatable, Sendable {
    let id: String
    let cosine: Double
    let basis: String
    /// Rank-based hint (`mutual_best`, `best`, `ranked_best_by_other`); never identity.
    var hint: String? = nil
}
