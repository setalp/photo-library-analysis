import Foundation
import SwiftUI

struct PublishedReportSnapshot: Sendable {
    let profile: PublishedProfile
    let summary: ReportDocument
    let graph: NamedPeopleGraph

    static func load(beside report: URL, client: any EngineCalling) async throws -> Self {
        let profile = try await PublishedProfile.load(beside: report, client: client)
        guard !profile.publicationID.isEmpty,
            profile.readerFile == (profile.readerFile as NSString).lastPathComponent,
            profile.readerFile.hasPrefix("connected-"), profile.readerFile.hasSuffix(".md"),
            profile.readerFile != "connected-profile.md"
        else { throw CocoaError(.fileReadCorruptFile) }
        let location = report.deletingLastPathComponent().appendingPathComponent(profile.readerFile)
        return await Task.detached {
            Self(
                profile: profile,
                summary: ReportDocument(location: location, markdown: profile.reader),
                graph: profile.graph)
        }.value
    }

    func page(at location: URL) throws -> ReportDocument {
        if location.path == summary.location.path {
            return ReportDocument(location: location, markdown: profile.reader)
        }
        return try ReportDocument(location: location, summary: summary)
    }

    func localPage(_ target: URL) -> URL? {
        guard let page = ReportDocument.localPage(target, beside: summary.location) else {
            return nil
        }
        guard page.lastPathComponent == "connected-profile.md" else { return page }
        var pinned = URLComponents(url: summary.location, resolvingAgainstBaseURL: false)!
        pinned.fragment = page.fragment
        return pinned.url
    }
}

struct PilotReportWindow: View {
    let report: URL
    let client: any EngineCalling
    @State private var pages: [URL] = []
    @State private var document: ReportDocument?
    @State private var loadError: String?
    @State private var visibleLine: String?
    @State private var readingPositions: [URL: String] = [:]
    @State private var snapshot: PublishedReportSnapshot?
    @State private var showsMarkdown = false
    @State private var topic = ProfileTopic.people
    @State private var selection: ProfileSelection?

    private var location: URL { pages.last ?? snapshot?.summary.location ?? report }

    var body: some View {
        VStack(spacing: 0) {
            if !pages.isEmpty {
                HStack {
                    Button {
                        pages.removeLast()
                    } label: {
                        Label("Back", systemImage: "chevron.left")
                    }
                    Spacer()
                }
                .padding(14)
                Divider()
            }
            if pages.isEmpty && snapshot != nil {
                HStack {
                    Text("Your connected profile").font(.title2.weight(.semibold))
                    Spacer()
                    Button(showsMarkdown ? "Visual profile" : "Read Markdown") {
                        showsMarkdown.toggle()
                    }
                }.padding(.horizontal, 24).padding(.vertical, 14)
                Divider()
            }
            if let document, document.location == location {
                if pages.isEmpty, !showsMarkdown, let snapshot {
                    VisualProfile(
                        profile: snapshot.profile, summary: snapshot.summary, graph: snapshot.graph,
                        topic: $topic, selection: $selection)
                } else {
                    readingView(document)
                }
            } else if let loadError {
                ContentUnavailableView {
                    Label("Report unavailable", systemImage: "doc.text")
                } description: {
                    Text(loadError)
                }
            } else {
                ProgressView("Opening report…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 850, minHeight: 565)
        .environment(
            \.openURL,
            OpenURLAction { target in
                if let page = snapshot?.localPage(target), page != location {
                    readingPositions[location] = visibleLine
                    pages.append(page)
                    return .handled
                }
                return .discarded
            }
        )
        .task(id: location) {
            guard let snapshot else { return }
            let target = location
            loadError = nil
            do {
                let page = try await Task.detached {
                    try snapshot.page(at: target)
                }.value
                if !Task.isCancelled && target == location { document = page }
            } catch {
                if !Task.isCancelled && target == location {
                    loadError = error.localizedDescription
                }
            }
        }
        .task(id: report) {
            do {
                let saved = try await PublishedReportSnapshot.load(beside: report, client: client)
                guard !Task.isCancelled else { return }
                snapshot = saved
                document = saved.summary
                if saved.profile.people.isEmpty {
                    topic = saved.profile.places.isEmpty ? .timeline : .places
                }
            } catch {
                if !Task.isCancelled { loadError = error.localizedDescription }
            }
        }
    }

    private func readingView(_ document: ReportDocument) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 13) {
                    ForEach(document.lines) { line in
                        reportLine(line, baseURL: document.location)
                    }
                }
                .scrollTargetLayout()
                .textSelection(.enabled)
                .padding(.horizontal, 34)
                .padding(.vertical, 31)
                .frame(maxWidth: 780, alignment: .leading)
                .frame(maxWidth: .infinity)
            }
            .scrollPosition(id: $visibleLine)
            .id(document.location)
            .task(id: document.location) {
                if let anchor = readingPositions[document.location] ?? document.location.fragment {
                    await Task.yield()
                    proxy.scrollTo(anchor, anchor: .top)
                }
            }
        }
    }

    @ViewBuilder private func reportLine(_ line: ReportDocument.Line, baseURL: URL) -> some View {
        if line.anchor {
            Color.clear.frame(height: 0).accessibilityHidden(true)
        } else if line.level > 0 {
            Text(line.markdown(relativeTo: baseURL))
                .font(
                    line.level == 1
                        ? .system(size: 34, weight: .semibold, design: .rounded)
                        : line.level == 2 ? .title2.weight(.semibold) : .headline
                )
                .padding(.top, line.level == 1 ? 0 : line.level == 2 ? 19 : 8)
                .accessibilityAddTraits(.isHeader)
        } else if line.bullet {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text("•").foregroundStyle(.secondary).accessibilityHidden(true)
                Text(line.markdown(relativeTo: baseURL)).lineSpacing(4)
            }
        } else {
            Text(line.markdown(relativeTo: baseURL)).lineSpacing(4)
        }
    }
}

struct ReportDocument: Sendable {
    struct Line: Identifiable, Sendable {
        let id: String
        let text: String
        let level: Int
        let bullet: Bool
        let anchor: Bool

        func markdown(relativeTo file: URL) -> AttributedString {
            (try? AttributedString(
                markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace),
                baseURL: file.deletingLastPathComponent())) ?? AttributedString(text)
        }
    }

    let location: URL
    let lines: [Line]

    struct Section: Identifiable {
        struct Card: Identifiable {
            let id: String
            let title: String?
            let lines: [Line]
        }
        let id: String
        let title: String
        let cards: [Card]
    }

    var sections: [Section] {
        let headings = lines.indices.filter { lines[$0].level == 2 }
        return zip(headings, headings.dropFirst() + [lines.count]).map { start, end in
            let group = lines[(start + 1)..<end]
            let subheadings = group.indices.filter { lines[$0].level == 3 }
            let entries =
                subheadings.isEmpty
                ? group.indices.filter { lines[$0].bullet && lines[$0].text.hasPrefix("**") }
                : subheadings
            let cards = [start] + entries
            let heading = lines[start]
            let contents = zip(cards, cards.dropFirst() + [end]).compactMap {
                a, b -> Section.Card? in
                let title = lines[a].level == 3 ? lines[a].text : nil
                let first = a == start || title != nil ? a + 1 : a
                guard b > first else { return nil }
                return .init(id: lines[a].id, title: title, lines: Array(lines[first..<b]))
            }
            return Section(id: heading.id, title: heading.text, cards: contents)
        }.filter { !$0.cards.isEmpty }
    }

    init(location: URL, markdown: String) {
        self.location = location
        lines = Self.parse(markdown)
    }

    init(location: URL, summary: ReportDocument) throws {
        self.location = location
        let savedLines = try Self.read(location)
        lines =
            location.lastPathComponent.hasPrefix("connected-complete-")
            ? Self.prioritizeFindings(in: savedLines, from: summary.lines) : savedLines
    }

    private static func read(_ location: URL) throws -> [Line] {
        let file = URL(fileURLWithPath: location.path)
        let markdown = try String(contentsOf: file, encoding: .utf8)
        return parse(markdown)
    }

    private static func parse(_ markdown: String) -> [Line] {
        return markdown.split(whereSeparator: \.isNewline).enumerated().compactMap {
            index, source in
            let line = source.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty else { return nil }
            let anchorPrefix = "<a id=\""
            if line.hasPrefix(anchorPrefix), line.hasSuffix("\"></a>") {
                let id = String(line.dropFirst(anchorPrefix.count).dropLast(6))
                return Line(id: id, text: "", level: 0, bullet: false, anchor: true)
            }
            let level = line.prefix { $0 == "#" }.count
            let isHeading = level > 0 && line.dropFirst(level).first == " "
            let bullet = line.hasPrefix("- ")
            let text = String(line.dropFirst(isHeading ? level + 1 : bullet ? 2 : 0))
            return Line(
                id: "line-\(index)", text: text, level: isHeading ? level : 0, bullet: bullet,
                anchor: false)
        }
    }

    private static func prioritizeFindings(in lines: [Line], from summary: [Line]) -> [Line] {
        let starts = lines.indices.filter { lines[$0].level == 2 }
        guard let first = starts.first else { return lines }

        let findings = summary.filter { $0.level == 3 }
        var ranks = [String: Int]()
        for (rank, finding) in findings.enumerated() where ranks[finding.text] == nil {
            ranks[finding.text] = rank
        }

        let cards = zip(starts, starts.dropFirst() + [lines.count]).map { start, end in
            let heading = lines[start]
            let title = Line(
                id: heading.id, text: heading.text, level: 3, bullet: false, anchor: false)
            return (
                start: start, rank: ranks[heading.text], lines: [title] + lines[(start + 1)..<end]
            )
        }
        let featured = cards.compactMap { card in
            card.rank.map { (rank: $0, start: card.start, lines: card.lines) }
        }.sorted { ($0.rank, $0.start) < ($1.rank, $1.start) }
        let evidence = cards.filter { $0.rank == nil }
        var ordered = Array(lines[..<first])
        if !featured.isEmpty {
            ordered.append(
                Line(
                    id: "report-findings", text: "Report findings", level: 2, bullet: false,
                    anchor: false))
            ordered.append(contentsOf: featured.flatMap(\.lines))
        }
        if !evidence.isEmpty {
            ordered.append(
                Line(
                    id: "supporting-evidence", text: "Supporting evidence", level: 2, bullet: false,
                    anchor: false))
            ordered.append(contentsOf: evidence.flatMap(\.lines))
        }
        return ordered
    }

    static func localPage(_ target: URL, beside report: URL) -> URL? {
        let folder = report.deletingLastPathComponent().resolvingSymlinksInPath()
            .standardizedFileURL.path
        guard target.isFileURL, target.pathExtension == "md",
            URL(fileURLWithPath: target.path).resolvingSymlinksInPath().deletingLastPathComponent()
                .standardizedFileURL.path == folder,
            target.lastPathComponent.hasPrefix("connected-")
        else { return nil }
        return target
    }
}
