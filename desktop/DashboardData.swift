import Foundation

struct NamedPeopleGraph: Equatable, Sendable {
    struct Node: Identifiable, Equatable, Sendable {
        let id: String
        let name: String
        let photos: Int
        let face: Person.Face?
    }
    struct Edge: Identifiable, Equatable, Sendable {
        let left: String
        let right: String
        let photos: Int
        var id: String { left + "/" + right }
    }
    let nodes: [Node]
    let edges: [Edge]
    struct Community: Identifiable, Equatable, Sendable {
        let id: String
        let members: [String]
        let unlinked: Bool
    }
    let communities: [Community]
    init(nodes: [Node], edges: [Edge]) {
        self.nodes = nodes
        self.edges = edges
        communities = Self.group(nodes: nodes, edges: edges)
    }
    // Greedy weighted modularity separates dense circles while retaining weak
    // bridges as between-group edges. Sorted IDs make equal-score choices stable.
    private static func group(nodes: [Node], edges: [Edge]) -> [Community] {
        let ids = nodes.map(\.id).sorted()
        let n = ids.count
        let index = Dictionary(
            uniqueKeysWithValues: ids.enumerated().map { ($0.element, $0.offset) })
        var members = ids.map { [$0] }
        var weights = Array(repeating: Array(repeating: 0.0, count: n), count: n)
        var degree = Array(repeating: 0.0, count: n)
        for edge in edges {
            let a = index[edge.left]!
            let b = index[edge.right]!
            let w = Double(edge.photos)
            weights[a][b] = w
            weights[b][a] = w
            degree[a] += w
            degree[b] += w
        }
        let total = Double(edges.reduce(0) { $0 + $1.photos })
        if total > 0 {
            while true {
                var best: (gain: Double, a: Int, b: Int)?
                for a in 0..<n where !members[a].isEmpty {
                    for b in (a + 1)..<n where !members[b].isEmpty && weights[a][b] > 0 {
                        let gain =
                            weights[a][b] / total - degree[a] * degree[b] / (2 * total * total)
                        if gain > 1e-12 && (best == nil || gain > best!.gain + 1e-12) {
                            best = (gain, a, b)
                        }
                    }
                }
                guard let best else { break }
                let a = best.a
                let b = best.b
                members[a] += members[b]
                members[b] = []
                degree[a] += degree[b]
                for c in 0..<n where c != a && c != b {
                    weights[a][c] += weights[b][c]
                    weights[c][a] = weights[a][c]
                }
            }
        }
        let linked = Set(edges.flatMap { [$0.left, $0.right] })
        var result = members.filter { !$0.isEmpty && $0.contains(where: { linked.contains($0) }) }
            .map { ids in Community(id: ids.min()!, members: ids.sorted(), unlinked: false) }
        result.sort {
            $0.members.count == $1.members.count
                ? $0.id < $1.id : $0.members.count > $1.members.count
        }
        let isolated = ids.filter { !linked.contains($0) }
        if !isolated.isEmpty {
            result.append(Community(id: "unlinked", members: isolated, unlinked: true))
        }
        return result
    }
}
struct MapPlace: Identifiable, Equatable, Sendable {
    let id: String
    let anchor: [Double]
    let title: String
    let label: String
    let category: String
    let radiusMetres: Double?
}

/// Fit the shortest longitude arc so places around the date line stay together.
struct MapBounds: Equatable {
    let latitude: Double
    let longitude: Double
    let latitudeSpan: Double
    let longitudeSpan: Double
    static func fit(_ points: [[Double]]) -> Self {
        guard !points.isEmpty else {
            return Self(latitude: 0, longitude: 0, latitudeSpan: 150, longitudeSpan: 360)
        }
        let latitudes = points.map { $0[0] }
        let longitudes = points.map { ($0[1] + 360).truncatingRemainder(dividingBy: 360) }.sorted()
        var largest = -1.0
        var start = longitudes[0]
        for i in longitudes.indices {
            let next = i + 1 < longitudes.count ? longitudes[i + 1] : longitudes[0] + 360
            let gap = next - longitudes[i]
            if gap > largest {
                largest = gap
                start = next.truncatingRemainder(dividingBy: 360)
            }
        }
        let arc = 360 - largest
        return Self(
            latitude: (latitudes.min()! + latitudes.max()!) / 2,
            longitude: (start + arc / 2).truncatingRemainder(dividingBy: 360),
            latitudeSpan: max(8, (latitudes.max()! - latitudes.min()!) * 1.35),
            longitudeSpan: max(10, arc * 1.35))
    }
    func longitudeOffset(_ value: Double) -> Double {
        let d = (value - longitude).truncatingRemainder(dividingBy: 360)
        return d > 180 ? d - 360 : (d < -180 ? d + 360 : d)
    }
}
