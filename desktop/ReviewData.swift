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
    var hidden: Bool? = nil
    /// The name the owner gave this person in Google Photos, when its people
    /// tags agree. Only a suggestion: the group stays unnamed until saved.
    var suggestedName: String? = nil
    struct Face: Decodable, Identifiable, Hashable, Sendable {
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
