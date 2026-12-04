import Foundation

@main struct CheckDashboard {
    static func main() {
        let nodes = ["L0", "L1", "L2", "R0", "R1", "R2", "I"].map {
            NamedPeopleGraph.Node(id: $0, name: $0, photos: 0, face: nil)
        }
        let edges = ["L", "R"].flatMap { group in
            [(0, 1), (0, 2), (1, 2)].map {
                NamedPeopleGraph.Edge(left: "\(group)\($0.0)", right: "\(group)\($0.1)", photos: 5)
            }
        } + [NamedPeopleGraph.Edge(left: "L0", right: "R0", photos: 1)]
        let graph = NamedPeopleGraph(nodes: nodes, edges: edges)
        precondition(graph.communities.filter { !$0.unlinked }.count == 2,
                     "Weak bridge collapsed two dense circles")
        precondition(graph.communities.first(where: { $0.unlinked })?.members == ["I"])
        precondition(Set(graph.communities.flatMap(\.members)) == Set(nodes.map(\.id)))
        precondition(graph.communities == NamedPeopleGraph(nodes: nodes.reversed(), edges: edges.reversed()).communities)
        precondition(NamedPeopleGraph(nodes: [], edges: []).communities.isEmpty)

        let bounds = MapBounds.fit([[0, 179.9], [0, -179.9]])
        precondition(abs(bounds.longitudeOffset(179.9) - bounds.longitudeOffset(-179.9)) < 1 && bounds.longitudeSpan == 10)
        print("Dashboard checks passed: stable communities, isolated people and date-line map bounds.")
    }
}
