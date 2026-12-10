import Foundation

/// Namespaced identities keep people and pets in one collection without sharing merge IDs.
enum FeedbackIdentity: Identifiable, Equatable {
    case person(Person)
    case animal(AnimalReviewGroup)

    var id: String {
        switch self {
        case .person(let person): "person/\(person.id)"
        case .animal(let animal): "animal/\(animal.id)"
        }
    }
    var displayName: String {
        switch self {
        case .person(let person): person.label ?? (person.owner ? "You" : "Unnamed person")
        case .animal(let animal): animal.displayName
        }
    }
    var isOwner: Bool {
        if case .person(let person) = self { return person.owner }
        return false
    }
    var isNamed: Bool {
        switch self {
        case .person(let person): ReviewData.isNamed(person)
        case .animal(let animal):
            !(animal.label ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        }
    }
    var photoCount: Int {
        switch self {
        case .person(let person): person.distinctAssets
        case .animal(let animal): animal.sightings
        }
    }
    func matches(_ query: String) -> Bool {
        let term = query.trimmingCharacters(in: .whitespacesAndNewlines)
        if term.isEmpty || displayName.localizedCaseInsensitiveContains(term) { return true }
        switch self {
        case .person: return isOwner && "You".localizedCaseInsensitiveContains(term)
        case .animal(let animal): return animal.species.localizedCaseInsensitiveContains(term)
        }
    }
    func canMerge(with other: Self) -> Bool {
        switch (self, other) {
        case (.person(let left), .person(let right)):
            return !left.differentFrom.contains(right.id) && !right.differentFrom.contains(left.id)
        case (.animal(let left), .animal(let right)): return left.species == right.species
        default: return false
        }
    }
    static func prioritized(people: [Person], animals: [AnimalReviewGroup]) -> [Self] {
        (people.map(Self.person) + animals.map(Self.animal)).sorted {
            if $0.isNamed != $1.isNamed { return !$0.isNamed }
            if $0.photoCount != $1.photoCount { return $0.photoCount > $1.photoCount }
            return $0.id < $1.id
        }
    }
    static func named(_ groups: [Self], recentPerson: String?, recentAnimal: String?) -> [Self] {
        let recent = Set(
            [recentPerson.map { "person/\($0)" }, recentAnimal.map { "animal/\($0)" }].compactMap {
                $0
            })
        return groups.filter(\.isNamed).sorted {
            if $0.isOwner != $1.isOwner { return $0.isOwner }
            if recent.contains($0.id) != recent.contains($1.id) { return recent.contains($0.id) }
            let order = $0.displayName.localizedStandardCompare($1.displayName)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }
    }
}
