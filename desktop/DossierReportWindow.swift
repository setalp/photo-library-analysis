import AppKit
import Foundation
import ImageIO
import SwiftUI

struct DossierReportWindow: View {
    let workspace: URL
    let resources: EngineResources
    /// The analysis model, read when maps are retried (it may finish
    /// installing after the window opens), so a place renamed by map work
    /// rewrites the profile; without it the profile is left out until the
    /// next run.
    let model: @MainActor () -> URL?
    /// This window's own Stop/reset scope; created once per window.
    @State private var scope: any EngineCalling
    private var client: any EngineCalling { scope }

    init(
        workspace: URL, client: any EngineCalling, resources: EngineResources,
        model: @escaping @MainActor () -> URL? = { nil }
    ) {
        self.workspace = workspace
        self.resources = resources
        self.model = model
        _scope = State(initialValue: client.scoped())
    }
    @State private var publication: DossierPublication?
    @State private var focus: String?
    @State private var section = "overview"
    @State private var expanded = Set<String>()
    @State private var visibleFinding: String?
    @State private var selected: DossierPrediction?
    @State private var sourceFinding: DossierPrediction?
    @State private var notice: String?
    @State private var loadError: String?
    @State private var loading = false
    @State private var checking = false
    /// The latest report was made by another app version: it is neither
    /// rebuilt nor deleted; the person starts a new run instead.
    @State private var otherVersion = false
    @State private var mapTask: Task<Void, Never>?
    @State private var sourceSelection: SavedSources?
    private struct SavedSources: Identifiable {
        let ids: [String]
        var id: String { ids.joined(separator: "/") }
    }
    private let sections = [
        ("overview", "Overview"), ("relationships", "People"), ("places", "Places"),
        ("work_education", "Work & education"), ("travel", "Travel"), ("dates", "Dates"),
        ("identity", "Identity"), ("timeline", "Timeline"),
        ("graph", "Connections"), ("markdown", "Full report"),
    ]

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("Library Atlas").font(.title2.weight(.semibold))
                if publication?.owner != nil {
                    Text("Your dossier").foregroundStyle(.secondary)
                }
                Spacer()
            }.padding(16)
            if let notice {
                Text(notice).font(.caption).foregroundStyle(.secondary).padding(.bottom, 8)
            }
            Divider()
            if otherVersion {
                ContentUnavailableView {
                    Label("Start a new run", systemImage: "arrow.triangle.2.circlepath")
                } description: {
                    Text(
                        "This report was made by another version of Library Atlas, so this version can’t open it. Start a new run from the main window to make a new report."
                    )
                } actions: {
                    Button("Open saved Markdown") {
                        NSWorkspace.shared.open(workspace.appendingPathComponent("dossier.md"))
                    }
                }
            } else if let publication, publication.owner == nil {
                ContentUnavailableView(
                    "This report has no owner",
                    systemImage: "person.crop.circle.badge.questionmark",
                    description: Text(publication.ownerNotice))
            } else if let publication {
                HSplitView {
                    List(selection: $section) {
                        ForEach(sections, id: \.0) { item in Text(item.1).tag(item.0) }
                    }.frame(minWidth: 150, idealWidth: 170, maxWidth: 220)
                    content(publication).frame(minWidth: 560)
                }
            } else if let loadError {
                ContentUnavailableView {
                    Label("Saved report unavailable", systemImage: "doc.text")
                } description: {
                    Text(loadError)
                } actions: {
                    Button("Open saved Markdown") {
                        NSWorkspace.shared.open(workspace.appendingPathComponent("dossier.md"))
                    }
                }
            } else {
                ProgressView("Opening saved dossier…").frame(
                    maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 850, minHeight: 565)
        .task { await load() }
        .task {
            // A run may save a newer report while this window is open.
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(8))
                if !Task.isCancelled { await followLatest() }
            }
        }
        .onChange(of: sheetOpen) { _, open in
            if !open { Task { await followLatest() } }
        }
        .onDisappear {
            // Stop the map work process too, not only the task waiting on it:
            // a preparation left running holds the workspace and blocks Resume.
            mapTask?.cancel()
            mapTask = nil
            scope.cancel()
        }
        .sheet(item: $sourceFinding) { finding in
            if let publication {
                DossierEvidenceView(
                    workspace: workspace, client: client, publication: publication, finding: finding
                )
            }
        }
        .sheet(item: $sourceSelection) { sources in
            if let publication {
                DossierEvidenceView(
                    workspace: workspace, client: client, publication: publication, finding: nil,
                    sourceIds: sources.ids
                )
            }
        }
        .sheet(item: $selected) { finding in
            if let publication { detail(finding, publication: publication) }
        }
    }

    /// A detail sheet keeps its report until it closes.
    private var sheetOpen: Bool {
        selected != nil || sourceFinding != nil || sourceSelection != nil
    }

    @ViewBuilder private func content(_ publication: DossierPublication) -> some View {
        if section == "markdown" {
            ScrollView {
                Text(publication.ownerReport).textSelection(.enabled).frame(
                    maxWidth: 900, alignment: .leading
                ).padding(28)
            }
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 20) {
                    Text(
                        section == "overview"
                            ? "Your dossier"
                            : sections.first { $0.0 == section }?.1 ?? section
                    )
                    .font(.largeTitle.weight(.semibold))
                    if section == "overview" {
                        if let narrative = publication.dossier.narrative {
                            VStack(alignment: .leading, spacing: 10) {
                                ForEach(Array(narrative.paragraphs.enumerated()), id: \.offset) {
                                    _, paragraph in
                                    Text(paragraph).font(.title3).textSelection(.enabled)
                                }
                                Text("A best-guess profile written from the findings below.")
                                    .font(.footnote).foregroundStyle(.secondary)
                            }
                        }
                        let summary = publication.overviewSummary(for: focus)
                        ForEach(Array(summary.prefix(6).enumerated()), id: \.offset) {
                            _, sentence in
                            Text(publication.summaryText(sentence)).textSelection(.enabled)
                        }
                        if let person = publication.owner {
                            HStack {
                                Text(person.initials).font(.title2.bold()).frame(
                                    width: 52, height: 52
                                ).background(.quaternary, in: Circle())
                                Text(
                                    person.origin == .documentary
                                        ? "Known through source documents"
                                        : "Observed on \(person.distinctDays) distinct days"
                                ).foregroundStyle(.secondary)
                                if let source = person.thumbnailSource {
                                    Button("View source") { sourceSelection = .init(ids: [source]) }
                                }
                            }
                        }
                        ForEach(
                            sections.filter {
                                !["overview", "timeline", "graph", "markdown"].contains($0.0)
                            }, id: \.0
                        ) { domain in
                            findingsSection(domain.0, title: domain.1, publication: publication)
                        }
                        DisclosureGroup("Analysis coverage") {
                            ForEach(publication.dossier.providers.keys.sorted(), id: \.self) {
                                key in
                                if let provider = publication.dossier.providers[key] {
                                    Text(
                                        "\(key.replacingOccurrences(of: "_", with: " ").capitalized): \(provider.reason ?? provider.status.rawValue)"
                                    ).font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }
                    } else if section == "timeline" {
                        let findings = publication.findings(for: focus).sorted {
                            ($0.period.observed.start?.label ?? "~", $0.id) < (
                                $1.period.observed.start?.label ?? "~", $1.id
                            )
                        }
                        ForEach(findings) { card($0, publication: publication) }
                        if findings.isEmpty {
                            Text("No dated findings yet.").foregroundStyle(.secondary)
                        }
                    } else if section == "graph" {
                        DossierConnectionGraph(
                            publication: publication, focus: focus,
                            onFinding: { finding in selected = finding })
                    } else {
                        findingsSection(section, title: "", publication: publication)
                    }
                }.scrollTargetLayout().padding(28).frame(maxWidth: 980, alignment: .leading)
            }.scrollPosition(id: $visibleFinding)
        }
    }

    private func animalSection(_ publication: DossierPublication) -> some View {
        let findings = publication.findings(for: focus, domain: "animals")
        let cards = publication.animalCards
        return VStack(alignment: .leading, spacing: 12) {
            if !cards.isEmpty || !findings.isEmpty {
                Text("Animals").font(.title2.weight(.semibold)).padding(.top, 12)
                if !cards.isEmpty {
                    DossierAnimalView(
                        cards: cards,
                        onOpenSource: { source in sourceSelection = .init(ids: [source]) })
                }
                ForEach(expanded.contains("animals") ? findings : Array(findings.prefix(6))) {
                    card($0, publication: publication)
                }
                if findings.count > 6 {
                    Button(
                        expanded.contains("animals") ? "Show fewer" : "Show all \(findings.count)"
                    ) {
                        if !expanded.insert("animals").inserted { expanded.remove("animals") }
                    }
                }
            }
        }
    }

    private func findingsSection(_ domain: String, title: String, publication: DossierPublication)
        -> some View
    {
        let findings = publication.findings(for: focus, domain: domain)
        let coverage = publication.people.first { $0.id == focus }?.coverage[domain]
        return VStack(alignment: .leading, spacing: 12) {
            if !title.isEmpty { Text(title).font(.title2.weight(.semibold)) }
            ForEach(expanded.contains(domain) ? findings : Array(findings.prefix(6))) { finding in
                card(finding, publication: publication)
            }
            if findings.isEmpty {
                Text(coverage?.reason ?? "Not assessed yet.").foregroundStyle(.secondary)
            } else if findings.count > 6 {
                Button(expanded.contains(domain) ? "Show fewer" : "Show all \(findings.count)") {
                    if !expanded.insert(domain).inserted { expanded.remove(domain) }
                }
            }
            if domain == "relationships" {
                animalSection(publication)
            }
            if domain == "places", publication.dossier.scope != nil {
                ForEach(publication.dossier.maps.filter { $0.targetId.hasPrefix("site/") }) { map in
                    DossierMapView(
                        card: map, workspace: workspace,
                        title: publication.mapTitle(siteID: map.siteId),
                        recovery: prepareMaps)
                    if let site = publication.dossier.geography?.sites.first(where: {
                        $0.subject.id == map.siteId
                    }), !site.sourceIds.isEmpty {
                        Button("Location sources") {
                            sourceSelection = .init(ids: Array(site.sourceIds.prefix(256)))
                        }
                    }
                }
            }
        }
    }

    private func card(_ finding: DossierPrediction, publication: DossierPublication) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Button {
                selected = finding
            } label: {
                VStack(alignment: .leading, spacing: 5) {
                    Text(finding.subjects.map(publication.label).joined(separator: " · ")).font(
                        .headline)
                    Text(finding.wording).foregroundStyle(.primary)
                    if !finding.detail.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(finding.detail).font(.subheadline).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if finding.domain == "relationships" {
                        ForEach(
                            finding.candidates.filter {
                                $0.leading && $0.predicate != .unresolvedConnection
                            }
                        ) { candidate in
                            Text(
                                "\(publication.label(candidate.subject)) — \(candidate.predicate.label)\(candidate.object.map { " → \(publication.label($0))" } ?? "")"
                            ).font(.subheadline).foregroundStyle(.secondary)
                        }
                    }
                }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }.buttonStyle(.plain)
            if !finding.period.effective.label.isEmpty {
                Text(finding.period.effective.label).font(.caption).foregroundStyle(.secondary)
            } else if !finding.period.observed.label.isEmpty {
                Text("Observed \(finding.period.observed.label)").font(.caption).foregroundStyle(
                    .secondary)
            }
            HStack {
                Button("Sources") { sourceFinding = finding }
            }
            ForEach(publication.dossier.maps.filter { $0.targetId.hasPrefix(finding.id + "/") }) {
                map in
                DossierMapView(
                    card: map, workspace: workspace,
                    title: publication.mapTitle(siteID: map.siteId),
                    recovery: prepareMaps)
            }
        }.padding(16).background(.quaternary.opacity(0.45), in: RoundedRectangle(cornerRadius: 12))
            .id(finding.id)
    }

    private func detail(_ finding: DossierPrediction, publication: DossierPublication) -> some View
    {
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Text(finding.wording).font(.title2)
                Spacer()
                Button("Done") { selected = nil }
            }
            Text(finding.detail).foregroundStyle(.secondary)
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    ForEach(finding.candidates) { candidate in
                        Text(
                            "\(publication.label(candidate.subject)) — \(candidate.predicate.label)\(candidate.object.map { " → \(publication.label($0))" } ?? "")"
                        ).font(.headline)
                        if let value = candidate.value.label {
                            Text(value).font(.body.weight(.medium))
                        }
                        Text(candidate.assessmentReason)
                        Text(
                            "\(candidate.assessment.rawValue.capitalized) · \(candidate.methodLabel)"
                        ).font(.caption).foregroundStyle(.secondary)
                    }
                }.frame(maxWidth: .infinity, alignment: .leading)
            }
            Button("Sources") {
                selected = nil
                sourceFinding = finding
            }
        }.padding(24).frame(width: 650, height: 510).textSelection(.enabled)
    }

    /// Always opens the latest report: only the latest one is kept.
    @MainActor private func load() async {
        guard !loading else { return }
        loading = true
        defer { loading = false }
        do {
            let saved = try await DossierPublication.load(workspace: workspace, client: client)
            guard !Task.isCancelled else { return }
            let selection = saved.focus(restoring: focus)
            publication = saved
            focus = selection.id
            notice = selection.notice
            loadError = nil
            otherVersion = false
        } catch {
            guard !Task.isCancelled else { return }
            if DossierPublicationStatus.isOtherVersion(error) {
                otherVersion = true
                publication = nil
                return
            }
            loadError = error.localizedDescription
            notice = publication == nil ? nil : loadError
        }
    }
    /// Publication IDs only tell whether this window shows the latest report;
    /// if it doesn’t, the latest one is loaded once no detail sheet is open.
    @MainActor private func followLatest() async {
        guard !checking, !loading, !sheetOpen else { return }
        checking = true
        defer { checking = false }
        guard
            let status = try? await DossierPublicationStatus.load(
                workspace: workspace, client: client), !Task.isCancelled,
            let latest = status.publicationId
        else { return }
        if !status.currentVersion {
            otherVersion = true
            publication = nil
        } else if latest != publication?.manifest.publicationId || otherVersion {
            await load()
        }
    }
    /// Map preparation runs beside the window: it never blocks reading or
    /// following the latest report, always prepares maps for the latest
    /// report, and stops when the window closes.
    @MainActor private func prepareMaps() {
        guard mapTask == nil else { return }
        client.resetCancellation()
        mapTask = Task { @MainActor in
            defer { mapTask = nil }
            do {
                var status: DossierMapWorkStatus?
                while status == nil {
                    try Task.checkCancellation()
                    // A run holds the workspace: wait for it rather than
                    // start a preparation that fails at once.
                    if DossierMapCommands.workspaceBusy(workspace) {
                        notice = "Maps will be prepared when the current run finishes."
                        try await Task.sleep(for: .seconds(15))
                        continue
                    }
                    let latest = try await DossierPublicationStatus.load(
                        workspace: workspace, client: client)
                    guard latest.currentVersion, let id = latest.publicationId else { return }
                    do {
                        status = try await DossierMapCommands.retry(
                            workspace: workspace, publication: id, resources: resources,
                            client: client, model: model())
                    } catch let error where DossierMapCommands.isWorkspaceBusy(error) {
                        notice = "Maps will be prepared when the current run finishes."
                        try await Task.sleep(for: .seconds(15))
                    }
                }
                guard let status, !Task.isCancelled else { return }
                notice =
                    status.state == .exhausted
                    ? "Maps paused after reaching this run’s time limit. The locations and their sources are still available."
                    : "Map preparation updated."
                await followLatest()
            } catch {
                if !Task.isCancelled && !(error is CancellationError) {
                    notice = error.localizedDescription
                }
            }
        }
    }
}

private struct DossierEvidenceView: View {
    let workspace: URL
    let client: any EngineCalling
    let publication: DossierPublication
    let finding: DossierPrediction?
    var sourceIds: [String] = []
    @Environment(\.dismiss) private var dismiss
    @State private var evidence: DossierEvidenceResponse?
    @State private var source: String?
    @State private var image: NSImage?
    @State private var error: String?
    @State private var sourceError: String?
    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Sources for this finding").font(.title2)
                Spacer()
                Button("Done") { dismiss() }
            }
            if let finding { Text(finding.wording) }
            if let evidence {
                Picker("Source", selection: $source) {
                    ForEach(evidence.sources) { row in
                        Text("\(row.captureDay ?? "Undated") · \(row.id.suffix(10))").tag(
                            Optional(row.id))
                    }
                }
                HSplitView {
                    VStack {
                        if let image {
                            GeometryReader { bounds in
                                let factor = min(
                                    bounds.size.width / max(1, image.size.width),
                                    bounds.size.height / max(1, image.size.height))
                                let width = image.size.width * factor
                                let height = image.size.height * factor
                                let regions = evidence.evidence.flatMap(\.sources).filter {
                                    $0.sourceId == source && $0.bbox?.count == 4
                                }
                                ZStack(alignment: .topLeading) {
                                    Image(nsImage: image).resizable().frame(
                                        width: width, height: height)
                                    ForEach(Array(regions.enumerated()), id: \.offset) {
                                        _, region in
                                        if let box = region.bbox {
                                            Rectangle().stroke(.orange, lineWidth: 2)
                                                .frame(
                                                    width: box[2] * width, height: box[3] * height
                                                )
                                                .offset(x: box[0] * width, y: box[1] * height)
                                        }
                                    }
                                }.frame(width: bounds.size.width, height: bounds.size.height)
                            }
                        } else if let sourceError {
                            Text(sourceError).foregroundStyle(.secondary)
                            Button("Locate source archive…", action: recoverArchive)
                        } else {
                            ProgressView("Loading verified original…")
                        }
                    }.frame(
                        minWidth: 300, idealWidth: 430, maxWidth: .infinity, maxHeight: .infinity)
                    ScrollView {
                        VStack(alignment: .leading, spacing: 14) {
                            ForEach(
                                evidence.evidence.filter { row in
                                    source == nil || row.rootSources.contains(source!)
                                }
                            ) { row in
                                Text(
                                    row.feature.appearanceDescription ?? row.feature.literal ?? row
                                        .feature.normalized ?? row.feature
                                        .value?.label ?? row.feature.feature?.replacingOccurrences(
                                            of: "_", with: " ") ?? "Saved source evidence")
                                Text(
                                    "\(row.binding.rawValue.replacingOccurrences(of: "_", with: " ")) · \(row.transcription.rawValue.replacingOccurrences(of: "_", with: " "))"
                                ).font(.caption).foregroundStyle(.secondary)
                                if row.feature.sourceKind == "ocr_text_only" {
                                    Text("Text position unavailable. Check the full photo.")
                                        .font(.caption).foregroundStyle(.secondary)
                                }
                            }
                        }.textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            .padding()
                    }.frame(minWidth: 280)
                }
            } else if let error {
                Text(error)
            } else {
                ProgressView("Reading saved evidence…")
            }
        }.padding(24).frame(width: 880, height: 620)
            .task {
                do {
                    let arguments =
                        finding.map {
                            ["publication-evidence", publication.manifest.publicationId, $0.id]
                        }
                        ?? (["publication-source-evidence", publication.manifest.publicationId]
                            + sourceIds)
                    let data = try await client.call(
                        workspace: workspace,
                        arguments: arguments)
                    let saved = try DossierContract.decoder().decode(
                        DossierEvidenceResponse.self, from: data)
                    try DossierContract.requireVersion(saved.schemaVersion)
                    guard saved.publicationId == publication.manifest.publicationId,
                        saved.predictionId == (finding?.id ?? ""),
                        saved.basisHash == publication.manifest.basisHash
                    else { throw CocoaError(.fileReadCorruptFile) }
                    guard !Task.isCancelled else { return }
                    evidence = saved
                    source =
                        finding?.sourceExamples.first(where: { id in
                            saved.sources.contains { $0.id == id }
                        }) ?? saved.sources.first?.id
                } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
            }
            .task(id: source) { await loadSource() }
    }
    @MainActor private func loadSource() async {
        image = nil
        sourceError = nil
        guard let source else { return }
        // One leased preview per detail view. Original bytes are removed only after
        // ImageIO has decoded its bounded thumbnail; no unbounded preview cache.
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(
            "atlas-preview-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: folder) }
        do {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let file = folder.appendingPathComponent("source")
            _ = try await client.call(
                workspace: workspace,
                arguments: [
                    "extract-publication-source", publication.manifest.publicationId, source,
                    "--output", file.path,
                ])
            try Task.checkCancellation()
            guard source == self.source else { return }
            guard let input = CGImageSourceCreateWithURL(file as CFURL, nil),
                let preview = CGImageSourceCreateThumbnailAtIndex(
                    input, 0,
                    [
                        kCGImageSourceCreateThumbnailFromImageAlways: true,
                        kCGImageSourceCreateThumbnailWithTransform: true,
                        kCGImageSourceThumbnailMaxPixelSize: 1600,
                        kCGImageSourceShouldCacheImmediately: true,
                    ] as CFDictionary)
            else { throw CocoaError(.fileReadCorruptFile) }
            image = NSImage(cgImage: preview, size: .zero)
        } catch {
            if !Task.isCancelled && source == self.source {
                sourceError = error.localizedDescription
            }
        }
    }
    private func recoverArchive() {
        let panel = NSOpenPanel()
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        panel.message = "Choose the original Takeout ZIP archives. Saved content hashes must match."
        guard panel.runModal() == .OK, let archive = panel.url, let source else { return }
        Task {
            do {
                _ = try await client.call(
                    workspace: workspace,
                    arguments: [
                        "locate-publication-source", publication.manifest.publicationId, source,
                        archive.path,
                    ])
                if source == self.source { await loadSource() }
            } catch { if source == self.source { sourceError = error.localizedDescription } }
        }
    }
}
