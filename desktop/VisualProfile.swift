import SwiftUI

struct PublishedProfile: Decodable, Sendable {
    let publicationID: String
    let readerFile: String
    let reader: String
    enum CodingKeys: String, CodingKey {
        case publicationID = "publication_id"
        case readerFile = "reader_file"
        case reader, people, relationships, circles, places, phases, occasions, interests
        case savedRecords = "records"
    }
    struct Finding: Decodable, Identifiable, Sendable {
        let id: String
        let title: String
        let label: String
        let period: String
        let status: String
        let assessment: String?
        let featured: Bool
        let body: [String]
        let people: [String]
        let days: Int
    }
    struct Person: Decodable, Identifiable, Sendable {
        let id: String
        let name: String
        let owner: Bool
        let findings: [Finding]

        var initials: String {
            name.split(whereSeparator: \.isWhitespace).prefix(2).compactMap(\.first)
                .map(String.init).joined().uppercased()
        }
    }
    struct Place: Decodable, Identifiable, Sendable {
        let finding: Finding
        let coordinates: [Double]
        let category: String
        let radiusM: Double?
        enum CodingKeys: String, CodingKey {
            case finding, coordinates, category
            case radiusM = "radius_m"
        }
        var id: String { finding.id }
    }
    struct Phase: Decodable, Identifiable, Sendable {
        let finding: Finding
        let start: String
        let end: String
        let track: String?
        var id: String { finding.id }
    }

    let people: [Person]
    let relationships: [Finding]
    let circles: [Finding]?
    let places: [Place]
    let phases: [Phase]
    let occasions: [Finding]
    let interests: [Finding]
    private let savedRecords: [Finding]?
    var records: [Finding] { savedRecords ?? [] }

    static func load(beside report: URL, client: any EngineCalling, publicationID: String? = nil)
        async throws -> Self
    {
        let data = try await client.call(
            workspace: report.deletingLastPathComponent(),
            arguments: ["published-profile"]
                + (publicationID.map { ["--publication-id", $0] } ?? []))
        return try await Task.detached { try JSONDecoder().decode(Self.self, from: data) }.value
    }

    var graph: NamedPeopleGraph {
        let nodes = people.map {
            NamedPeopleGraph.Node(id: $0.id, name: $0.name, photos: 0, face: nil)
        }
        let edges = relationships.compactMap { finding -> NamedPeopleGraph.Edge? in
            guard finding.people.count == 2 else { return nil }
            return .init(
                left: finding.people[0], right: finding.people[1], photos: max(1, finding.days))
        }
        return NamedPeopleGraph(nodes: nodes, edges: edges)
    }
}

enum ProfileTopic: String, CaseIterable, Identifiable {
    case people = "People"
    case places = "Places"
    case timeline = "Timeline"
    case dates = "Important dates"
    case interests = "Interests"
    case records = "Records"
    var id: Self { self }
    var artwork: String {
        switch self {
        case .people: "person.2"
        case .places: "map"
        case .timeline: "clock"
        case .dates: "calendar"
        case .interests: "sparkles"
        case .records: "doc.text"
        }
    }

    func includes(_ title: String) -> Bool {
        let title = title.lowercased()
        return switch self {
        case .people: title.contains("relationship") || title == "recurring circles"
        case .places:
            title == "homes, work and study" || ["places", "venues", "visits"].contains(title)
        case .timeline: title == "life chapters and travel" || title == "life events"
        case .dates: title.hasPrefix("important dates")
        case .interests: title.hasPrefix("activities")
        case .records:
            ![Self.people, .places, .timeline, .dates, .interests].contains { $0.includes(title) }
        }
    }
}

enum ProfileSelection: Equatable {
    case person(String)
    case finding(String)
}

struct VisualProfile: View {
    let profile: PublishedProfile
    let summary: ReportDocument
    let graph: NamedPeopleGraph
    @Binding var topic: ProfileTopic
    @Binding var selection: ProfileSelection?
    @State private var placeFilter = "All types"
    @State private var allPhases = false

    private var visiblePlaces: [PublishedProfile.Place] {
        profile.places.filter { placeFilter == "All types" || $0.category == placeFilter }
    }
    private var selectedFinding: String? {
        if case .finding(let id) = selection { return id }
        return nil
    }
    private var visiblePhases: [PublishedProfile.Phase] {
        let featured = profile.phases.filter { $0.finding.featured }
        return allPhases || featured.isEmpty ? profile.phases : featured
    }

    var body: some View {
        VStack(spacing: 0) {
            Picker("Report section", selection: $topic) {
                ForEach(ProfileTopic.allCases) { section in
                    Label(section.rawValue, systemImage: section.artwork).tag(section)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            .onChange(of: topic) { _, _ in selection = nil }
            Divider()
            switch topic {
            case .people where !profile.people.isEmpty:
                split(content: people, detail: peopleDetail)
            case .places where !profile.places.isEmpty:
                split(content: places, detail: placeDetail)
            case .timeline where !profile.phases.isEmpty:
                split(content: timeline, detail: phaseDetail)
            case .dates where !profile.occasions.isEmpty:
                split(
                    content: gallery(
                        "Important dates and celebrations", findings: profile.occasions,
                        showSpans: false),
                    detail: galleryDetail(profile.occasions))
            case .interests where !profile.interests.isEmpty:
                split(
                    content: gallery(
                        "Activities and interests", findings: profile.interests, showSpans: true),
                    detail: galleryDetail(profile.interests))
            case .records where !profile.records.isEmpty:
                split(
                    content: gallery(
                        "Document records", findings: profile.records, showSpans: false),
                    detail: galleryDetail(profile.records))
            default:
                ScrollView { summaryCards.padding(24).frame(maxWidth: 1100) }
                    .frame(maxWidth: .infinity)
            }
        }
    }

    private func split<Content: View, Detail: View>(content: Content, detail: Detail) -> some View {
        HStack(alignment: .top, spacing: 0) {
            ScrollView { content.padding(22).frame(maxWidth: .infinity, alignment: .leading) }
                .frame(maxWidth: .infinity)
            Divider()
            ScrollView { detail.padding(22).frame(maxWidth: .infinity, alignment: .leading) }
                .frame(width: 340)
                .background(.quaternary.opacity(0.23))
        }
    }

    private var circles: [PublishedProfile.Finding] { profile.circles ?? [] }

    private var people: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("People and relationships").font(.title2.weight(.semibold))
            PublishedRelationshipGraph(
                people: profile.people, links: profile.relationships,
                groups: graph.communities, selection: $selection
            )
            Text("Select a person or a line to see its evidence.")
                .font(.caption).foregroundStyle(.secondary)
            if !circles.isEmpty {
                Text("Recurring circles").font(.headline)
                LazyVStack(alignment: .leading, spacing: 5) {
                    ForEach(circles) { group in
                        findingButton(group, subtitle: group.label)
                    }
                }
            }
            if !profile.relationships.isEmpty {
                Text("Connections").font(.headline)
                LazyVStack(alignment: .leading, spacing: 5) {
                    ForEach(profile.relationships) { link in
                        findingButton(link, subtitle: link.label)
                    }
                }
            }
        }
    }

    @ViewBuilder private var peopleDetail: some View {
        if case .person(let id) = selection,
            let member = profile.people.first(where: { $0.id == id })
        {
            VStack(alignment: .leading, spacing: 16) {
                Text(member.name).font(.title2.weight(.semibold))
                Text(
                    member.owner
                        ? "Marked as the library owner in face review."
                        : "Name assigned in face review."
                )
                .font(.callout).foregroundStyle(.secondary)
                let links = profile.relationships.filter { $0.people.contains(id) }
                if !links.isEmpty {
                    Text("Relationships").font(.headline)
                    ForEach(links) { link in findingButton(link, subtitle: link.label) }
                }
                let groups = circles.filter { $0.people.contains(id) }
                if !groups.isEmpty {
                    Text("Circles").font(.headline)
                    ForEach(groups) { group in findingButton(group, subtitle: group.label) }
                }
                ForEach(member.findings) { finding in
                    ProfileFindingDetail(finding: finding, report: summary.location)
                    Divider()
                }
                if links.isEmpty && groups.isEmpty && member.findings.isEmpty {
                    Text("The published report has no individual findings for this person.")
                        .font(.callout).foregroundStyle(.secondary)
                }
            }
        } else if let circle = circles.first(where: { $0.id == selectedFinding }) {
            ProfileFindingDetail(finding: circle, report: summary.location)
        } else if let link = profile.relationships.first(where: { $0.id == selectedFinding })
            ?? profile.relationships.first ?? circles.first
        {
            ProfileFindingDetail(finding: link, report: summary.location)
        } else {
            selectionPrompt("Select a person to see their report evidence.", icon: "person.2")
        }
    }

    private var places: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Places and visits").font(.title2.weight(.semibold))
                Spacer()
                Picker("Place type", selection: $placeFilter) {
                    Text("All types").tag("All types")
                    ForEach(Array(Set(profile.places.map(\.category))).sorted(), id: \.self) {
                        category in
                        Text(category).tag(category)
                    }
                }.fixedSize()
            }
            ProfileMapView(
                places: visiblePlaces.map { place in
                    MapPlace(
                        id: place.id, anchor: place.coordinates,
                        title: place.finding.title, label: place.finding.label,
                        category: place.category,
                        radiusMetres: place.radiusM
                    )
                },
                selectedPlace: visiblePlaces.first(where: { $0.id == selectedFinding })?.id
                    ?? visiblePlaces.first?.id,
                selectPlace: { selection = .finding($0) }
            )
            HStack(spacing: 12) {
                ForEach(Array(Set(visiblePlaces.map(\.category))).sorted(), id: \.self) {
                    category in
                    Label(category, systemImage: "circle.fill")
                        .foregroundStyle(ProfileMapView.markerColor(category))
                }
            }.font(.caption)
            LazyVStack(alignment: .leading, spacing: 5) {
                ForEach(visiblePlaces) { place in
                    findingButton(
                        place.finding, subtitle: place.category,
                        color: ProfileMapView.markerColor(place.category))
                }
            }
        }
    }

    @ViewBuilder private var placeDetail: some View {
        if let place = visiblePlaces.first(where: { $0.id == selectedFinding })
            ?? visiblePlaces.first
        {
            ProfileFindingDetail(finding: place.finding, report: summary.location)
        }
    }

    private var timeline: some View {
        VStack(alignment: .leading, spacing: 12) {
            ProfileTimeline(phases: visiblePhases, selected: selectedFinding) {
                selection = .finding($0)
            }
            if profile.phases.contains(where: { $0.finding.featured }),
                profile.phases.contains(where: { !$0.finding.featured })
            {
                Button(allPhases ? "Show report highlights" : "Show all timeline findings") {
                    allPhases.toggle()
                    selection = nil
                }
            }
        }
    }

    @ViewBuilder private var phaseDetail: some View {
        if let phase = visiblePhases.first(where: { $0.id == selectedFinding })
            ?? visiblePhases.min(by: { $0.start < $1.start })
        {
            ProfileFindingDetail(finding: phase.finding, report: summary.location)
        }
    }

    private func gallery(_ title: String, findings: [PublishedProfile.Finding], showSpans: Bool)
        -> some View
    {
        let spans = findings.map { finding in
            finding.period.split(separator: " ").compactMap { reportDay(String($0)) }
        }
        let extent = spans.flatMap { $0 }
        let minimum = extent.min() ?? 0
        let span = max(1, (extent.max() ?? minimum) - minimum)
        return VStack(alignment: .leading, spacing: 14) {
            Text(title).font(.title2.weight(.semibold))
            if showSpans && !extent.isEmpty {
                Text("Bars show the observed date range for each subject.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            LazyVGrid(
                columns: [GridItem(.adaptive(minimum: 190), spacing: 11)], alignment: .leading,
                spacing: 11
            ) {
                ForEach(Array(findings.enumerated()), id: \.element.id) { index, finding in
                    let active = (selectedFinding ?? findings.first?.id) == finding.id
                    Button {
                        selection = .finding(finding.id)
                    } label: {
                        VStack(alignment: .leading, spacing: 9) {
                            Image(systemName: topic.artwork).foregroundStyle(Color.accentColor)
                            Text(finding.title).font(.headline)
                            Text(finding.period).font(.caption).foregroundStyle(.secondary)
                            if showSpans, let first = spans[index].first,
                                let last = spans[index].last
                            {
                                GeometryReader { geometry in
                                    let x =
                                        geometry.size.width * CGFloat(first - minimum)
                                        / CGFloat(span)
                                    let width =
                                        geometry.size.width * CGFloat(last - first) / CGFloat(span)
                                    ZStack(alignment: .leading) {
                                        Capsule().fill(.quaternary)
                                        Capsule().fill(Color.accentColor.opacity(0.68))
                                            .frame(width: max(5, width)).offset(
                                                x: min(x, max(0, geometry.size.width - 5)))
                                    }
                                }.frame(height: 4)
                            }
                        }.padding(13).frame(
                            maxWidth: .infinity, minHeight: 110, alignment: .topLeading
                        )
                        .background(
                            active
                                ? Color.accentColor.opacity(0.12) : Color.secondary.opacity(0.08),
                            in: RoundedRectangle(cornerRadius: 11))
                    }.buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder private func galleryDetail(_ findings: [PublishedProfile.Finding]) -> some View {
        if let finding = findings.first(where: { $0.id == selectedFinding }) ?? findings.first {
            ProfileFindingDetail(finding: finding, report: summary.location)
        }
    }

    private var summaryCards: some View {
        let sections = summary.sections.filter { topic.includes($0.title) }
        return VStack(alignment: .leading, spacing: 20) {
            if sections.isEmpty {
                selectionPrompt(
                    "The published report has no findings in this section.", icon: topic.artwork)
            }
            ForEach(sections) { section in
                Text(section.title == "work education" ? "Work and education" : section.title)
                    .font(.title2.weight(.semibold))
                LazyVGrid(
                    columns: [GridItem(.adaptive(minimum: 340), spacing: 14)], alignment: .leading,
                    spacing: 14
                ) {
                    ForEach(section.cards) { card in
                        VStack(alignment: .leading, spacing: 9) {
                            if let title = card.title { Text(title).font(.headline) }
                            ForEach(card.lines) { line in
                                ReportParagraph(
                                    text: line.bullet ? "- " + line.text : line.text,
                                    report: summary.location)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(16)
                        .background(
                            .quaternary.opacity(0.38), in: RoundedRectangle(cornerRadius: 12))
                    }
                }
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func findingButton(
        _ finding: PublishedProfile.Finding, subtitle: String, color: Color = .accentColor
    ) -> some View {
        Button {
            selection = .finding(finding.id)
        } label: {
            HStack(spacing: 8) {
                Circle().fill(color).frame(width: 7, height: 7)
                VStack(alignment: .leading, spacing: 3) {
                    Text(finding.title).font(.callout.weight(.medium))
                    if !subtitle.isEmpty && !finding.title.hasSuffix(subtitle) {
                        Text(subtitle).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.secondary)
            }
            .padding(.horizontal, 9)
            .padding(.vertical, 6)
            .background(
                selectedFinding == finding.id ? color.opacity(0.13) : .clear,
                in: RoundedRectangle(cornerRadius: 7)
            )
            .contentShape(Rectangle())
        }.buttonStyle(.plain)
    }

    private func selectionPrompt(_ text: String, icon: String) -> some View {
        Label(text, systemImage: icon).font(.callout).foregroundStyle(.secondary)
    }
}

private struct ProfileFindingDetail: View {
    let finding: PublishedProfile.Finding
    let report: URL

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(finding.title).font(.title2.weight(.semibold))
            if !finding.label.isEmpty && !finding.title.hasSuffix(finding.label) {
                Text(finding.label).font(.headline).foregroundStyle(Color.accentColor)
            }
            if !finding.period.isEmpty {
                Text(finding.period).font(.callout).foregroundStyle(.secondary)
            }
            if !finding.status.isEmpty {
                Text(
                    finding.assessment
                        ?? (finding.status == "participant-confirmed"
                            ? "Confirmed by you" : finding.status.capitalized)
                )
                .font(.caption).foregroundStyle(.secondary)
            }
            Divider()
            Text("Why this finding").font(.headline)
            ForEach(Array(finding.body.enumerated()), id: \.offset) { _, entry in
                ReportParagraph(text: entry, report: report)
            }
        }.textSelection(.enabled)
    }
}

private struct ReportParagraph: View {
    let text: String
    let report: URL
    var body: some View {
        let bullet = text.hasPrefix("- ")
        let content = bullet ? String(text.dropFirst(2)) : text
        let rich =
            (try? AttributedString(
                markdown: content,
                options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace),
                baseURL: report.deletingLastPathComponent()
            )) ?? AttributedString(content)
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            if bullet { Text("•").foregroundStyle(.secondary).accessibilityHidden(true) }
            Text(rich).lineSpacing(3)
        }.font(.callout).textSelection(.enabled)
    }
}

private struct PublishedRelationshipGraph: View {
    let people: [PublishedProfile.Person]
    let links: [PublishedProfile.Finding]
    let groups: [NamedPeopleGraph.Community]
    @Binding var selection: ProfileSelection?

    private var columns: Int { min(2, max(1, groups.count)) }
    private var cellHeight: CGFloat {
        let largest = groups.map { $0.members.count }.max() ?? 1
        return CGFloat(max(230, ((largest + 2) / 3) * 75 + 35))
    }
    private var height: CGFloat { cellHeight * CGFloat((groups.count + columns - 1) / columns) }

    var body: some View {
        GeometryReader { geometry in
            let layout = positions(width: geometry.size.width)
            let labels = labelPositions(layout, size: geometry.size)
            ZStack {
                Canvas { context, _ in
                    for link in links {
                        guard let ends = endpoints(link, layout) else { continue }
                        var segment = Path()
                        segment.move(to: ends.0)
                        segment.addLine(to: ends.1)
                        let active = selection == .finding(link.id)
                        context.stroke(
                            segment,
                            with: .color(
                                active || link.featured ? .accentColor : .secondary.opacity(0.38)),
                            lineWidth: active ? 3 : (link.featured ? 1.7 : 0.9))
                    }
                }
                .contentShape(Rectangle())
                .gesture(
                    SpatialTapGesture().onEnded { event in
                        let closest = links.compactMap {
                            link -> (PublishedProfile.Finding, CGFloat)? in
                            guard let ends = endpoints(link, layout) else { return nil }
                            return (link, distance(event.location, to: ends))
                        }.min { $0.1 < $1.1 }
                        if let closest, closest.1 <= 14 { selection = .finding(closest.0.id) }
                    })
                ForEach(links) { link in
                    if let label = labels[link.id] {
                        Button {
                            selection = .finding(link.id)
                        } label: {
                            Text(link.label).font(.system(size: 9, weight: .medium))
                                .lineLimit(2).frame(maxWidth: 108)
                                .padding(.horizontal, 4).padding(.vertical, 3)
                                .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 5))
                        }
                        .buttonStyle(.plain)
                        .position(label)
                        .help(link.title)
                    }
                }
                ForEach(people) { person in
                    if let vertex = layout[person.id] {
                        Button {
                            selection = .person(person.id)
                        } label: {
                            VStack(spacing: 4) {
                                Text(person.initials)
                                    .font(.caption.weight(.semibold))
                                    .frame(width: 33, height: 33)
                                    .foregroundStyle(vertex.color)
                                    .background(.background, in: Circle())
                                    .overlay {
                                        Circle().strokeBorder(
                                            vertex.color,
                                            lineWidth: selection == .person(person.id) ? 3 : 1.2)
                                    }
                                Text(person.name)
                                    .font(.system(size: 10, weight: .semibold)).lineLimit(2)
                                    .multilineTextAlignment(.center).frame(width: 92)
                                    .background(
                                        .regularMaterial, in: RoundedRectangle(cornerRadius: 5))
                            }
                        }.buttonStyle(.plain).position(vertex.point)
                            .accessibilityLabel(person.name).help(person.name)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(height: max(230, height))
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 14))
    }

    private struct Vertex {
        let point: CGPoint
        let color: Color
    }

    private func positions(width: CGFloat) -> [String: Vertex] {
        let colors: [Color] = [.teal, .indigo, .blue, .purple, .brown, .orange]
        let cellWidth = width / CGFloat(columns)
        var result: [String: Vertex] = [:]
        for (index, group) in groups.enumerated() {
            let origin = CGPoint(
                x: CGFloat(index % columns) * cellWidth, y: CGFloat(index / columns) * cellHeight)
            let color = group.unlinked ? Color.secondary : colors[index % colors.count]
            for (offset, id) in group.members.enumerated() {
                let point: CGPoint
                if group.members.count == 1 {
                    point = CGPoint(x: origin.x + cellWidth / 2, y: origin.y + cellHeight / 2)
                } else if group.members.count <= 6 && !group.unlinked {
                    let angle = CGFloat(offset) * 2 * .pi / CGFloat(group.members.count) - .pi / 2
                    point = CGPoint(
                        x: origin.x + cellWidth / 2 + cos(angle) * max(32, cellWidth / 2 - 51),
                        y: origin.y + cellHeight / 2 + sin(angle) * (cellHeight / 2 - 42)
                    )
                } else {
                    point = CGPoint(
                        x: origin.x + cellWidth * CGFloat(1 + offset % 3 * 2) / 6,
                        y: origin.y + 49 + CGFloat(offset / 3) * 73)
                }
                result[id] = Vertex(point: point, color: color)
            }
        }
        return result
    }

    private func endpoints(_ link: PublishedProfile.Finding, _ layout: [String: Vertex]) -> (
        CGPoint, CGPoint
    )? {
        guard link.people.count == 2, let a = layout[link.people[0]], let b = layout[link.people[1]]
        else { return nil }
        return (a.point, b.point)
    }

    private func labelPositions(_ layout: [String: Vertex], size: CGSize) -> [String: CGPoint] {
        let selectedLinks = links.filter { selection == .finding($0.id) }
        let labeledLinks = links.filter {
            selection != .finding($0.id) && ($0.featured || links.count <= 9)
        }
        func frame(_ point: CGPoint, width: CGFloat, height: CGFloat) -> CGRect {
            CGRect(x: point.x - width / 2, y: point.y - height / 2, width: width, height: height)
        }
        var occupied = layout.values.map { frame($0.point, width: 99, height: 61) }
        var positions: [String: CGPoint] = [:]
        for link in selectedLinks + labeledLinks {
            guard let (start, end) = endpoints(link, layout) else { continue }
            let dx = end.x - start.x
            let dy = end.y - start.y
            let length = max(1, hypot(dx, dy))
            let fractions: [CGFloat] = [0.5, 0.35, 0.65]
            let offsets: [CGFloat] = [0, -18, 18, -35, 35]
            let proposals = fractions.flatMap { fraction in
                let x = start.x + fraction * dx
                let y = start.y + fraction * dy
                return offsets.map { offset in
                    CGPoint(x: x - offset * (dy / length), y: y + offset * (dx / length))
                }
            }
            if let position = proposals.first(where: { point in
                let rect = frame(point, width: 118, height: 30)
                return CGRect(origin: .zero, size: size).contains(rect)
                    && !occupied.contains(where: { $0.intersects(rect) })
            }) {
                positions[link.id] = position
                occupied.append(frame(position, width: 118, height: 30))
            }
        }
        return positions
    }

    private func distance(_ point: CGPoint, to ends: (CGPoint, CGPoint)) -> CGFloat {
        let dx = ends.1.x - ends.0.x
        let dy = ends.1.y - ends.0.y
        let projection =
            ((point.x - ends.0.x) * dx + (point.y - ends.0.y) * dy) / max(1, dx * dx + dy * dy)
        let t = min(1, max(0, projection))
        return hypot(point.x - ends.0.x - t * dx, point.y - ends.0.y - t * dy)
    }
}

private struct ProfileTimeline: View {
    let phases: [PublishedProfile.Phase]
    let selected: String?
    let choose: (String) -> Void

    var body: some View {
        let ordered = phases.sorted { ($0.start, $0.end, $0.id) < ($1.start, $1.end, $1.id) }
        let first = ordered.first?.start ?? ""
        let last = ordered.map(\.end).max() ?? ""
        let start = reportDay(first) ?? 0
        let range = max(1, (reportDay(last) ?? start) - start)
        VStack(alignment: .leading, spacing: 15) {
            Text("Life chapters and travel").font(.title2.weight(.semibold))
            Text("Bars span the first and last dated observations for each finding.")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Text(String(first.prefix(4)))
                Spacer()
                Text(String(last.prefix(4)))
            }.font(.caption.monospacedDigit()).foregroundStyle(.secondary)
            ForEach(ordered) { phase in
                let active = (selected ?? ordered.first?.id) == phase.id
                Button {
                    choose(phase.id)
                } label: {
                    VStack(alignment: .leading, spacing: 6) {
                        GeometryReader { geometry in
                            let rowStart = reportDay(phase.start) ?? start
                            let rowEnd = reportDay(phase.end) ?? rowStart
                            let x = CGFloat(rowStart - start) / CGFloat(range) * geometry.size.width
                            let width =
                                CGFloat(rowEnd - rowStart) / CGFloat(range) * geometry.size.width
                            ZStack(alignment: .leading) {
                                Capsule().fill(.quaternary)
                                Capsule().fill(Color.accentColor.opacity(active ? 1 : 0.5))
                                    .frame(width: max(6, width)).offset(
                                        x: min(x, max(0, geometry.size.width - 6)))
                            }
                        }.frame(height: 5)
                        Text(phase.finding.title).font(.callout.weight(.medium))
                        Text(
                            [phase.track, phase.finding.period].compactMap { $0 }.joined(
                                separator: " · ")
                        )
                        .font(.caption.monospacedDigit()).foregroundStyle(.secondary)
                    }
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        active ? Color.accentColor.opacity(0.11) : .clear,
                        in: RoundedRectangle(cornerRadius: 9)
                    )
                    .contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        }
    }

}

private func reportDay(_ date: String) -> Int? {
    let values = date.split(separator: "-").compactMap { Int($0) }
    guard values.count == 3, date.count == 10 else { return nil }
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = TimeZone(secondsFromGMT: 0)!
    let components = DateComponents(year: values[0], month: values[1], day: values[2])
    return calendar.date(from: components).map { Int($0.timeIntervalSince1970 / 86400) }
}
