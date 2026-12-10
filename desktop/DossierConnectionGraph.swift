import SwiftUI

/// A saved-result projection. Parallel roles and period segments remain separate
/// edges; the bounded picture is a window onto the complete connection list.
struct DossierConnectionProjection {
    struct Edge: Identifiable {
        let prediction: DossierPrediction
        let candidate: DossierCandidate
        let source: DossierEntity
        let target: DossierEntity
        var id: String { prediction.id + "/" + candidate.id }
        var pair: String { [source.id, target.id].sorted().joined(separator: "/") }
        var tentative: Bool { candidate.assessment == .plausible }
        var role: String {
            let label: String
            switch candidate.predicate {
            case .relativeOf: label = "Relative of"
            case .schoolConnection: label = "School connection with"
            case .caregiverOf: label = "Caregiver of"
            case .householdConnection: label = "Household connection with"
            case .employedBy: label = "Employed by"
            case .enrolledAt: label = "Enrolled at"
            case .householdAnimal: label = "Household animal connection"
            case .animalAssociation: label = "Recurring animal connection"
            default: label = candidate.predicate.label
            }
            return tentative ? "Possible \(label.lowercased())" : label
        }
        var period: String {
            if !prediction.period.effective.label.isEmpty {
                return prediction.period.effective.label
            }
            if !prediction.period.observed.label.isEmpty {
                return "Seen \(prediction.period.observed.label)"
            }
            return "Period unknown"
        }
        var description: String {
            "\(source.owner ? "You" : source.displayLabel) → \(target.owner ? "You" : target.displayLabel): \(role) · \(period)"
        }
    }
    let nodes: [DossierEntity]
    let edges: [Edge]
    let visibleNodes: [DossierEntity]
    let visibleEdges: [Edge]
    let center: String?
    var hasOverflow: Bool { visibleNodes.count < nodes.count || visibleEdges.count < edges.count }

    init(publication: DossierPublication, focus: String?, nodeLimit: Int = 12) {
        let entities = publication.dossier.entities.filter {
            [.person, .documentSubject, .organization, .animal].contains($0.subject.kind)
                && publication.includes($0.subject)
        }
        let byID = Dictionary(entities.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        let roles: Set<DossierPredicate> = [
            .parentOf, .partnerOf, .spouseOf, .siblingOf, .relativeOf, .friendOf, .colleagueOf,
            .schoolConnection, .caregiverOf, .householdConnection, .unresolvedConnection,
            .employedBy, .enrolledAt, .householdAnimal, .animalAssociation,
        ]
        var allEdges: [Edge] = []
        for prediction in publication.findings(for: publication.owner?.id) {
            for candidate in prediction.candidates where candidate.leading {
                guard roles.contains(candidate.predicate),
                    candidate.assessment == .supported || candidate.assessment == .plausible,
                    let source = byID[candidate.subject.id],
                    let object = candidate.object, let target = byID[object.id],
                    source.subject == candidate.subject, target.subject == object,
                    source.id == publication.owner?.id || target.id == publication.owner?.id,
                    source.id != target.id
                else { continue }
                allEdges.append(
                    Edge(
                        prediction: prediction, candidate: candidate, source: source, target: target
                    ))
            }
        }
        var degree: [String: Int] = [:]
        for edge in allEdges {
            degree[edge.source.id, default: 0] += 1
            degree[edge.target.id, default: 0] += 1
        }
        let anchor = publication.owner?.id
        let neighbors = Set(
            allEdges.filter { $0.source.id == anchor || $0.target.id == anchor }
                .flatMap { [$0.source.id, $0.target.id] })
        nodes = entities.filter { $0.id == anchor || neighbors.contains($0.id) }.sorted {
            left, right in
            if (left.id == anchor) != (right.id == anchor) { return left.id == anchor }
            if neighbors.contains(left.id) != neighbors.contains(right.id) {
                return neighbors.contains(left.id)
            }
            if degree[left.id, default: 0] != degree[right.id, default: 0] {
                return degree[left.id, default: 0] > degree[right.id, default: 0]
            }
            if left.distinctDays != right.distinctDays {
                return left.distinctDays > right.distinctDays
            }
            return left.id < right.id
        }
        center = nodes.first?.id
        edges = allEdges.sorted { left, right in
            let leftFocused = left.source.id == anchor || left.target.id == anchor
            let rightFocused = right.source.id == anchor || right.target.id == anchor
            if leftFocused != rightFocused { return leftFocused }
            if left.tentative != right.tentative { return !left.tentative }
            if left.period != right.period { return left.period < right.period }
            return left.id < right.id
        }
        visibleNodes = Array(nodes.prefix(min(12, max(6, nodeLimit))))
        let visible = Set(visibleNodes.map(\.id))
        var counts: [String: Int] = [:]
        var picture: [Edge] = []
        for edge in edges where visible.contains(edge.source.id) && visible.contains(edge.target.id)
        {
            // Extra parallel periods/roles remain individually selectable in the
            // complete list, instead of becoming an ambiguous combined edge.
            if counts[edge.pair, default: 0] < 3 && picture.count < 24 {
                picture.append(edge)
                counts[edge.pair, default: 0] += 1
            }
        }
        visibleEdges = picture
    }
}

struct DossierConnectionGraph: View {
    let publication: DossierPublication
    let focus: String?
    let onFinding: (DossierPrediction) -> Void
    @State private var allConnections = false
    @State private var selectedEdge: String?

    var body: some View {
        GeometryReader { geometry in
            let limit = geometry.size.width >= 1200 ? 12 : geometry.size.width >= 800 ? 9 : 6
            let graph = DossierConnectionProjection(
                publication: publication, focus: focus, nodeLimit: limit)
            let size = CGSize(width: max(geometry.size.width, 300), height: 420)
            let positions = positions(graph, size: size)
            let labels = labelPositions(graph, positions: positions, size: size)
            let drawnEdges = graph.visibleEdges.filter { labels[$0.id] != nil }
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("Connections").font(.title3.weight(.semibold))
                    Spacer()
                    Button("All \(graph.edges.count) connections") { allConnections = true }
                        .disabled(graph.nodes.isEmpty)
                }
                if graph.edges.isEmpty {
                    ContentUnavailableView(
                        "No leading connections in this report", systemImage: "person.2",
                        description: Text(
                            "Individual findings retain their evidence and alternatives.")
                    )
                    .frame(height: 420)
                } else {
                    ZStack {
                        Canvas { context, _ in
                            for edge in drawnEdges {
                                let curve = curve(
                                    edge, graph: graph, positions: positions, label: labels[edge.id]
                                )
                                var path = Path()
                                path.move(to: curve.start)
                                path.addQuadCurve(to: curve.end, control: curve.control)
                                let color =
                                    edge.id == selectedEdge ? Color.accentColor : Color.secondary
                                context.stroke(
                                    path, with: .color(color.opacity(0.65)),
                                    style: StrokeStyle(
                                        lineWidth: edge.id == selectedEdge ? 2 : 1,
                                        dash: edge.tentative ? [5, 4] : []))
                                context.fill(curve.arrow, with: .color(color))
                            }
                        }.accessibilityHidden(true)
                        ForEach(drawnEdges) { edge in
                            Button {
                                selectedEdge = edge.id
                                onFinding(edge.prediction)
                            } label: {
                                VStack(spacing: 2) {
                                    Text(edge.role).font(.caption.weight(.medium)).lineLimit(2)
                                        .fixedSize(horizontal: false, vertical: true)
                                    Text(edge.period).font(.caption2).foregroundStyle(.secondary)
                                        .lineLimit(1)
                                        .fixedSize(horizontal: false, vertical: true)
                                }
                                .frame(width: 130).padding(.horizontal, 7).padding(.vertical, 5)
                                .frame(width: 144, height: 54)
                                .background(
                                    Color(nsColor: .controlBackgroundColor),
                                    in: RoundedRectangle(cornerRadius: 7)
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 7).stroke(
                                        Color.secondary.opacity(0.25)))
                            }
                            .buttonStyle(.plain).position(labels[edge.id] ?? .zero)
                            .help(edge.description).accessibilityLabel(edge.description)
                            .accessibilityHint("Open the saved finding and its evidence")
                        }
                        ForEach(graph.visibleNodes) { node in
                            Button {
                                select(node, graph: graph)
                            } label: {
                                VStack(spacing: 4) {
                                    Image(systemName: symbol(node)).font(.title3)
                                        .frame(width: 36, height: 36)
                                        .background(
                                            node.id == publication.owner?.id
                                                ? Color.accentColor.opacity(0.2)
                                                : Color.gray.opacity(0.12), in: Circle())
                                    Text(publication.label(node.subject)).font(
                                        .caption.weight(.medium)
                                    )
                                    .multilineTextAlignment(.center).lineLimit(2)
                                    .frame(width: 120)
                                }.padding(4).frame(width: 128, height: 76).background(
                                    .background, in: RoundedRectangle(cornerRadius: 6))
                            }
                            .buttonStyle(.plain).position(positions[node.id] ?? .zero)
                            .accessibilityLabel(publication.label(node.subject))
                            .help(
                                node.origin == .documentary
                                    ? "Known through source documents" : node.displayLabel)
                        }
                    }.frame(width: size.width, height: size.height)
                }
                Text(
                    "Arrows follow the saved role direction. Dashed lines show possible connections. ‘Seen’ dates describe the evidence, not a confirmed role period."
                )
                .font(.caption).foregroundStyle(.secondary)
                if graph.hasOverflow || drawnEdges.count < graph.visibleEdges.count {
                    Button(
                        "Showing \(graph.visibleNodes.count) of \(graph.nodes.count) identities and \(drawnEdges.count) of \(graph.edges.count) connections. See all…"
                    ) {
                        allConnections = true
                    }.buttonStyle(.plain).font(.caption).foregroundStyle(Color.accentColor)
                }
            }
        }
        .frame(minHeight: 530)
        .sheet(isPresented: $allConnections) { connectionList }
    }

    private var connectionList: some View {
        let graph = DossierConnectionProjection(publication: publication, focus: focus)
        return VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("All saved connections").font(.title2)
                Spacer()
                Button("Done") { allConnections = false }.keyboardShortcut(.cancelAction)
            }
            List {
                Section("Identities") {
                    ForEach(graph.nodes) { node in
                        Button {
                            allConnections = false
                            select(node, graph: graph)
                        } label: {
                            Label(publication.label(node.subject), systemImage: symbol(node))
                        }.buttonStyle(.plain)
                    }
                }
                Section("Roles and periods") {
                    ForEach(graph.edges) { edge in
                        Button {
                            allConnections = false
                            selectedEdge = edge.id
                            onFinding(edge.prediction)
                        } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(
                                    "\(publication.label(edge.source.subject)) → \(publication.label(edge.target.subject))"
                                )
                                Text("\(edge.role) · \(edge.period)").font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                        }.buttonStyle(.plain).help("Open the saved finding and its evidence")
                    }
                }
            }
        }.padding(20).frame(minWidth: 600, minHeight: 500)
    }

    private func select(_ node: DossierEntity, graph: DossierConnectionProjection) {
        if let edge = graph.edges.first(where: {
            $0.source.id == node.id || $0.target.id == node.id
        }) {
            onFinding(edge.prediction)
        }
    }
    private func symbol(_ node: DossierEntity) -> String {
        if node.subject.kind == .organization { return "building.2" }
        if node.subject.kind == .animal { return "pawprint" }
        return node.origin == .documentary ? "person.text.rectangle" : "person.crop.circle"
    }
    private func positions(_ graph: DossierConnectionProjection, size: CGSize) -> [String: CGPoint]
    {
        var result: [String: CGPoint] = [:]
        let center = CGPoint(x: size.width / 2, y: size.height / 2)
        for (index, node) in graph.visibleNodes.enumerated() {
            if index == 0 {
                result[node.id] = center
                continue
            }
            let angle =
                Double(index - 1) * 2 * .pi / Double(max(graph.visibleNodes.count - 1, 1)) - .pi / 2
            result[node.id] = CGPoint(
                x: center.x + cos(angle) * max(size.width / 2 - 72, 65),
                y: center.y + sin(angle) * 155)
        }
        return result
    }
    private func curve(
        _ edge: DossierConnectionProjection.Edge, graph: DossierConnectionProjection,
        positions: [String: CGPoint], label: CGPoint? = nil
    ) -> ConnectionCurve {
        if let label {
            return ConnectionCurve(
                start: positions[edge.source.id] ?? .zero,
                end: positions[edge.target.id] ?? .zero, through: label)
        }
        let parallel = graph.visibleEdges.filter { $0.pair == edge.pair }
        let offset =
            Double(parallel.firstIndex(where: { $0.id == edge.id }) ?? 0) - Double(
                parallel.count - 1) / 2
        return ConnectionCurve(
            start: positions[edge.source.id] ?? .zero,
            end: positions[edge.target.id] ?? .zero,
            offset: offset * (edge.source.id < edge.target.id ? 96 : -96))
    }

    private func labelPositions(
        _ graph: DossierConnectionProjection, positions: [String: CGPoint],
        size: CGSize
    ) -> [String: CGPoint] {
        var occupied = positions.values.map {
            CGRect(x: $0.x - 66, y: $0.y - 42, width: 132, height: 84)
        }
        var result: [String: CGPoint] = [:]
        let bounds = CGRect(origin: .zero, size: size).insetBy(dx: 4, dy: 4)
        var grid: [CGPoint] = []
        for y in stride(from: 34.0, through: size.height - 34, by: 28) {
            for x in stride(from: 78.0, through: size.width - 78, by: 28) {
                grid.append(CGPoint(x: x, y: y))
            }
        }
        for edge in graph.visibleEdges {
            let preferred = curve(edge, graph: graph, positions: positions).midpoint
            let candidates = ([preferred] + grid).sorted {
                hypot($0.x - preferred.x, $0.y - preferred.y)
                    < hypot($1.x - preferred.x, $1.y - preferred.y)
            }
            if let position = candidates.first(where: { point in
                let box = CGRect(x: point.x - 76, y: point.y - 30, width: 152, height: 60)
                return bounds.contains(box) && !occupied.contains { $0.intersects(box) }
            }) {
                result[edge.id] = position
                occupied.append(
                    CGRect(x: position.x - 76, y: position.y - 30, width: 152, height: 60))
            }
        }
        return result
    }
}

private struct ConnectionCurve {
    let start: CGPoint
    let end: CGPoint
    let control: CGPoint
    var midpoint: CGPoint {
        CGPoint(x: (start.x + 2 * control.x + end.x) / 4, y: (start.y + 2 * control.y + end.y) / 4)
    }
    var arrow: Path {
        let angle = atan2(end.y - control.y, end.x - control.x)
        var path = Path()
        path.move(to: end)
        path.addLine(to: CGPoint(x: end.x - cos(angle - 0.5) * 9, y: end.y - sin(angle - 0.5) * 9))
        path.addLine(to: CGPoint(x: end.x - cos(angle + 0.5) * 9, y: end.y - sin(angle + 0.5) * 9))
        path.closeSubpath()
        return path
    }
    init(start: CGPoint, end: CGPoint, offset: Double) {
        let distance = max(hypot(end.x - start.x, end.y - start.y), 1)
        control = CGPoint(
            x: (start.x + end.x) / 2 - (end.y - start.y) / distance * offset,
            y: (start.y + end.y) / 2 + (end.x - start.x) / distance * offset)
        func inset(_ point: CGPoint, toward: CGPoint) -> CGPoint {
            let length = max(hypot(toward.x - point.x, toward.y - point.y), 1)
            return CGPoint(
                x: point.x + (toward.x - point.x) / length * 24,
                y: point.y + (toward.y - point.y) / length * 24)
        }
        self.start = inset(start, toward: control)
        self.end = inset(end, toward: control)
    }

    init(start: CGPoint, end: CGPoint, through: CGPoint) {
        func inset(_ point: CGPoint) -> CGPoint {
            let distance = max(hypot(through.x - point.x, through.y - point.y), 1)
            let dx = (through.x - point.x) / distance
            let dy = (through.y - point.y) / distance
            let boundary = min(68 / max(abs(dx), 0.0001), 42 / max(abs(dy), 0.0001)) + 5
            return CGPoint(
                x: point.x + dx * boundary,
                y: point.y + dy * boundary)
        }
        self.start = inset(start)
        self.end = inset(end)
        control = CGPoint(
            x: 2 * through.x - (self.start.x + self.end.x) / 2,
            y: 2 * through.y - (self.start.y + self.end.y) / 2)
    }
}
