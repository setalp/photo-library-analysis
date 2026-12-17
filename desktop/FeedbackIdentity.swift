import Foundation

enum ReviewDomain: String, Sendable { case person, animal }

/// A handle locates a row. Check its evidence and saved decisions before reusing a selection.
enum FeedbackIdentity: Identifiable, Equatable, Sendable {
    case person(Person)
    case animal(AnimalReviewGroup)

    var domain: ReviewDomain {
        if case .person = self { return .person }
        return .animal
    }
    var key: String {
        switch self {
        case .person(let p): p.id
        case .animal(let a): a.id
        }
    }
    var id: String { domain.rawValue + "/" + key }
    var label: String? {
        switch self {
        case .person(let p): p.label
        case .animal(let a): a.label
        }
    }
    var suggestion: String? {
        if case .person(let p) = self { return p.suggestedName }
        return nil
    }
    var isOwner: Bool {
        if case .person(let p) = self { return p.owner }
        return false
    }
    var isNamed: Bool { isOwner || label != nil }
    var displayName: String {
        if let label { return label }
        switch self {
        case .person: return isOwner ? "You" : "Unnamed person"
        case .animal(let a): return a.displayName
        }
    }
    var photoCount: Int {
        switch self {
        case .person(let p): p.distinctAssets
        case .animal(let a): a.sightings
        }
    }
    var photos: Set<String> {
        switch self {
        case .person(let p): Set(p.faces.map(\.asset))
        case .animal(let a): a.photoIds
        }
    }
    var faces: [Person.Face] {
        if case .person(let p) = self { return p.faces }
        return []
    }
    func matches(_ query: String) -> Bool {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if term.isEmpty || displayName.localizedStandardContains(term)
            || suggestion?.localizedStandardContains(term) == true
        {
            return true
        }
        switch self {
        case .person:
            return (isOwner && "You".localizedStandardContains(term))
                || "person".localizedStandardContains(term)
        case .animal(let a): return a.species.localizedStandardContains(term)
        }
    }
    func canMerge(with other: Self) -> Bool {
        guard id != other.id else { return false }
        switch (self, other) {
        case (.person(let left), .person(let right)):
            return !left.differentFrom.contains(right.id) && !right.differentFrom.contains(left.id)
        case (.animal(let left), .animal(let right)):
            return left.species == right.species && !left.hasConflictingSightings
                && !right.hasConflictingSightings
                && !left.incompatibleGroups.contains(right.id)
                && !right.incompatibleGroups.contains(left.id)
        default: return false
        }
    }
    func sameSubject(as other: Self?) -> Bool {
        guard let other, id == other.id, label == other.label, isOwner == other.isOwner else {
            return false
        }
        switch (self, other) {
        case (.person(let p), .person(let q)):
            return Set(p.faces) == Set(q.faces)
        case (.animal(let a), .animal(let b)):
            return a.species == b.species && a.members == b.members && a.photoIds == b.photoIds
        default: return false
        }
    }
}

struct ReviewSnapshot: Decodable, Sendable {
    struct People: Decodable, Sendable {
        let revision: String
        let groups: [Person]
        let sequence: Int
        let undoSequence: Int?
        let undoAction: String?
    }
    let people: People
    let animals: AnimalReviewSnapshot
    let token: String
    let noFacesFound: Bool
    func revision(_ domain: ReviewDomain) -> String {
        domain == .person ? people.revision : animals.revision
    }
}

struct ReviewCatalog: Sendable {
    let snapshot: ReviewSnapshot
    let visible: [FeedbackIdentity]
    let hidden: [FeedbackIdentity]
    let byID: [String: FeedbackIdentity]
    let included: [FeedbackIdentity]
    let owner: FeedbackIdentity?
    let counts: String
    init(_ source: ReviewSnapshot) {
        snapshot = source
        var all: [FeedbackIdentity] = source.people.groups.map { .person($0) }
        all.append(contentsOf: source.animals.groups.map { .animal($0) })
        all.sort {
            $0.photoCount == $1.photoCount ? $0.id < $1.id : $0.photoCount > $1.photoCount
        }
        func isHidden(_ row: FeedbackIdentity) -> Bool {
            switch row {
            case .person(let p): p.hidden == true
            case .animal(let a): source.animals.hidden.contains(a.id)
            }
        }
        hidden = all.filter(isHidden)
        visible = all.filter { !isHidden($0) }
        byID = Dictionary(uniqueKeysWithValues: visible.map { ($0.id, $0) })
        owner = visible.first(where: \.isOwner)
        included = visible.filter(\.isNamed).sorted { a, b in
            if a.isOwner != b.isOwner { return a.isOwner }
            return a.displayName.localizedStandardCompare(b.displayName) == .orderedAscending
        }
        let people = included.filter { $0.domain == .person }.count
        let pets = included.count - people
        counts =
            "\(people) \(people == 1 ? "person" : "people") and \(pets) \(pets == 1 ? "pet" : "pets") named"
    }
    static func load(_ data: Data) throws -> ReviewCatalog {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        let source = try decoder.decode(ReviewSnapshot.self, from: data)
        guard source.animals.schemaVersion == "animal-review-1",
            Set(source.people.groups.map(\.id)).count == source.people.groups.count,
            Set(source.animals.groups.map(\.id)).count == source.animals.groups.count
        else { throw CocoaError(.fileReadCorruptFile) }
        return ReviewCatalog(source)
    }
}

struct ReviewUndo: Equatable {
    let domain: ReviewDomain
    let revision: String
    let hide: Bool
    init?(_ domain: ReviewDomain, in snapshot: ReviewSnapshot) {
        self.domain = domain
        revision = snapshot.revision(domain)
        switch domain {
        case .person:
            guard snapshot.people.undoSequence != nil else { return nil }
            hide = snapshot.people.undoAction == "hide"
        case .animal:
            hide = snapshot.animals.lastHidden != nil
            guard hide || snapshot.animals.canUndo else { return nil }
        }
    }
}
