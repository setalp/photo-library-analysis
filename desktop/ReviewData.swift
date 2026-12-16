import Combine
import Foundation

enum IdentityReviewAvailability {
    static let waitingMessage = "Finish face scouting before reviewing identities"
    static func isWaiting(_ message: String?) -> Bool {
        guard let message else { return false }
        let text = message.trimmingCharacters(in: .whitespacesAndNewlines)
        if text == waitingMessage { return true }
        guard let data = text.data(using: .utf8),
            let row = try? JSONSerialization.jsonObject(with: data) as? [String: Any]
        else { return false }
        return row["error"] as? String == waitingMessage
    }
}

struct Person: Decodable, Identifiable, Equatable, Sendable {
    var id: String
    var label: String?
    var owner: Bool
    var distinctAssets: Int
    var faces: [Face]
    var differentFrom: [String]
    /// The name the owner gave this person in Google Photos, when its people
    /// tags agree. Only a suggestion: the group stays unnamed until saved.
    var suggestedName: String? = nil
    /// Other groups Google Photos tags with the same name.
    var sameNameGroups: Int? = nil
    struct Face: Decodable, Identifiable, Equatable, Sendable {
        let id: String
        let asset: String
        let thumbnail: String
        let thumbnailKey: String
        init(id: String, asset: String, thumbnail: String) {
            self.id = id
            self.asset = asset
            self.thumbnail = thumbnail
            thumbnailKey = "\(id)/\(thumbnail.hashValue)"
        }
        private enum CodingKeys: String, CodingKey { case id, asset, thumbnail }
        init(from decoder: Decoder) throws {
            let row = try decoder.container(keyedBy: CodingKeys.self)
            self.init(
                id: try row.decode(String.self, forKey: .id),
                asset: try row.decode(String.self, forKey: .asset),
                thumbnail: try row.decode(String.self, forKey: .thumbnail))
        }
    }
}

/// Face review observes this small state, never inference progress or map updates.
@MainActor final class FaceReviewState: ObservableObject {
    @Published var people: [Person] = []
    @Published var busy = false
    @Published var allowed = true
    @Published var error: String?
    @Published var savingIgnores = false
    @Published var recentPerson: String?
    var canSave: Bool { allowed && !savingIgnores }
}

/// Built when people/suggestions change, not when a card is selected or scrolled.
struct MergeBrowseIndex {
    let eligible: [Person]
    let recommended: [Person]
    let other: [Person]
    let byID: [String: Person]
    init(
        people: [Person] = [], primary: Person? = nil, recommendedIDs: [String] = [],
        rankedIDs: [String] = []
    ) {
        let rejected = Set(primary?.differentFrom ?? [])
        let available = people.filter { candidate in
            candidate.id != primary?.id && !rejected.contains(candidate.id)
                && !(primary.map { candidate.differentFrom.contains($0.id) } ?? false)
        }
        let lookup = Dictionary(
            available.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        byID = lookup
        var seen = Set<String>()
        recommended = recommendedIDs.compactMap { id in
            guard seen.insert(id).inserted else { return nil }
            return lookup[id]
        }
        let rankedOthers = rankedIDs.compactMap { id -> Person? in
            guard seen.insert(id).inserted else { return nil }
            return lookup[id]
        }
        other = rankedOthers + available.filter { !seen.contains($0.id) }
        eligible = recommended + other
    }
    func search(_ query: String) -> [Person] {
        query.isEmpty
            ? other
            : eligible.filter {
                ($0.label ?? "Unnamed person").localizedCaseInsensitiveContains(query)
            }
    }
}
// Prepare complete values off the UI thread, then publish each collection once.
enum ReviewData {
    static func isNamed(_ person: Person) -> Bool {
        person.owner
            || !(person.label ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static func namedGroups(_ people: [Person], recent: String?) -> [Person] {
        people.filter(isNamed).sorted { left, right in
            if left.owner != right.owner { return left.owner }
            if (left.id == recent) != (right.id == recent) { return left.id == recent }
            let order = (left.label ?? "").localizedStandardCompare(right.label ?? "")
            return order == .orderedSame ? left.id < right.id : order == .orderedAscending
        }
    }

    static func reviewPriority(_ people: [Person]) -> [Person] {
        people.sorted { left, right in
            let leftReviewed = isNamed(left)
            let rightReviewed = isNamed(right)
            if leftReviewed != rightReviewed { return !leftReviewed }
            if left.distinctAssets != right.distinctAssets {
                return left.distinctAssets > right.distinctAssets
            }
            return left.id < right.id
        }
    }

    static func mainGroup(in people: [Person]) -> Person? {
        people.sorted { left, right in
            if left.owner != right.owner { return left.owner }
            if (left.label != nil) != (right.label != nil) { return left.label != nil }
            if left.distinctAssets != right.distinctAssets {
                return left.distinctAssets > right.distinctAssets
            }
            return left.id < right.id
        }.first
    }

    static func people(_ data: Data, excluding: Set<String>) throws -> [Person] {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        var people = try decoder.decode([Person].self, from: data)
        for index in people.indices {
            people[index].faces.removeAll { excluding.contains($0.asset) }
            people[index].distinctAssets = Set(people[index].faces.map(\.asset)).count
        }
        people.removeAll { $0.faces.isEmpty }
        let active = Set(people.map(\.id))
        for index in people.indices {
            people[index].differentFrom.removeAll { !active.contains($0) }
        }
        people.sort {
            if ($0.label != nil) != ($1.label != nil) { return $0.label != nil }
            return $0.distinctAssets == $1.distinctAssets
                ? $0.id < $1.id : $0.distinctAssets > $1.distinctAssets
        }
        return people
    }
}

/// A result started before a save or a newer refresh must never replace it.
struct ReviewRequestGate {
    private var generation = 0
    mutating func begin() -> Int {
        generation += 1
        return generation
    }
    mutating func invalidate() { generation += 1 }
    func accepts(_ request: Int) -> Bool { request == generation }
}
