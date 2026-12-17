import AppKit
import SwiftUI
import WebKit

/// The AI dossier, then the quiz and the score, for the run on screen.
struct CloudDossierWindow: View {
    enum Page: Hashable {
        case dossier, quiz, score
    }
    @ObservedObject var cloud: CloudModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var page = Page.dossier
    @State private var selected: String?
    @State private var confirmingAgain = false
    @State private var confirmingDelete = false

    var body: some View {
        VStack(spacing: 0) {
            content
            Divider()
            bar.padding(.horizontal, 20).padding(.vertical, 12)
        }
        .frame(minWidth: 760, minHeight: 560)
        .onAppear(perform: choosePage)
        .onChange(of: cloud.quiz?.complete) { _, complete in
            if complete == true, page == .quiz { page = .score }
        }
        .alert(
            "Pay for another try?", isPresented: payAgainShown,
            presenting: cloud.payAgain
        ) { question in
            Button("Send again") { cloud.answerPayAgain(question, true) }
            Button("Not now", role: .cancel) { cloud.answerPayAgain(question, false) }
        } message: { question in
            Text(question.message)
        }
        .confirmationDialog(
            "Create the dossier again?", isPresented: $confirmingAgain
        ) {
            Button("Delete and set up again…", role: .destructive) {
                guard cloud.createAgain() else { return }
                openWindow(id: "cloud-setup")
                dismissWindow(id: "cloud-dossier")
            }
        } message: {
            Text(
                "This deletes this dossier and the quiz, your answers included, from this Mac now. Sending again costs about \(CloudModel.dossierPrice) again."
            )
        }
        .confirmationDialog(
            "Delete the AI dossier?", isPresented: $confirmingDelete
        ) {
            Button("Delete AI dossier", role: .destructive) {
                guard cloud.deleteDossier() else { return }
                dismissWindow(id: "cloud-dossier")
            }
        } message: {
            Text(
                "This removes from this Mac the dossier, the quiz and your answers, and the text that was sent or prepared for sending. A list of the requests sent stays, without their text, so Google's copies can still be deleted: each is deleted once its result is saved, and a delete that failed is tried again later. The local report is not touched."
            )
        }
    }

    private var payAgainShown: Binding<Bool> {
        Binding(get: { cloud.payAgain != nil }, set: { if !$0 { cloud.payAgain = nil } })
    }

    @ViewBuilder private var content: some View {
        if cloud.stage == .hidden {
            CloudNotOffered()
        } else if cloud.running {
            progress
        } else if page == .score, let quiz = cloud.quiz {
            CloudScoreView(quiz: quiz, legend: cloud.legend)
        } else if page == .quiz, cloud.quiz != nil {
            CloudQuizView(cloud: cloud)
        } else if let dossier = cloud.dossier {
            HStack(spacing: 0) {
                CloudDossierText(dossier: dossier, legend: cloud.legend, selected: $selected)
                Divider()
                CloudWhosWho(dossier: dossier, legend: cloud.legend, selected: $selected)
                    .frame(width: 290)
            }
        } else {
            empty
        }
    }

    private var progress: some View {
        VStack(spacing: 14) {
            ProgressView().controlSize(.large)
            Text(cloud.progressText).font(.title3)
            if case .waiting(_, _, false) = cloud.activity {
                Text("No connection to Google right now; trying again.")
                    .foregroundStyle(.orange)
            }
            Text(
                "You can close this window. The app keeps going, and picks the same job up again if you quit."
            )
            .foregroundStyle(.secondary)
            // Gone once the job has ended at Google and only its result is being saved.
            if cloud.stoppable {
                Button("Stop", role: .destructive) { cloud.stop() }
                    .help(
                        "Cancels the job at Google and deletes its copy. Sending again costs again."
                    )
            }
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var empty: some View {
        VStack(spacing: 12) {
            Text(cloud.blocked ? "Google sent back no text" : "No AI dossier yet").font(.title3)
            if let notice = cloud.notice {
                Text(notice).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    .frame(maxWidth: 460)
            }
            Button(cloud.blocked ? "Try again…" : "Set up…") { openWindow(id: "cloud-setup") }
                .buttonStyle(.borderedProminent)
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var bar: some View {
        HStack(spacing: 12) {
            if let report = cloud.run?.appendingPathComponent("dossier.md") {
                Button("View local report") { openWindow(id: "connected-profile", value: report) }
                    .buttonStyle(.link)
            }
            if let notice = cloud.notice, cloud.dossier != nil {
                Text(notice).font(.caption).foregroundStyle(.orange).lineLimit(2)
            }
            Spacer()
            if cloud.dossier != nil && !cloud.running {
                // Not while the text to send is made, or the key checked.
                Group {
                    Button("Delete AI dossier…") { confirmingDelete = true }
                    Button("Create again…") { confirmingAgain = true }
                }
                .disabled(cloud.activity != nil)
                if page != .dossier {
                    Button("Back to the dossier") { page = .dossier }
                }
                if page != .quiz, let quiz = cloud.quiz, !quiz.complete {
                    Button("Continue the quiz") { page = .quiz }.buttonStyle(.borderedProminent)
                } else if page != .score, cloud.quiz?.complete == true {
                    Button("See my score") { page = .score }.buttonStyle(.borderedProminent)
                } else if cloud.quiz == nil {
                    Button("Continue to the quiz") {
                        cloud.writeStatements()
                        page = .quiz
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(cloud.activity != nil || cloud.busyElsewhere)
                    .help(
                        cloud.busyElsewhere
                            ? "Another run's AI dossier is being made; the quiz can start once it ends."
                            : "Gemini writes \(CloudChecks.wanted) statements about you from the dossier; about \(CloudModel.quizPrice)."
                    )
                }
            }
        }
    }

    private func choosePage() {
        guard let quiz = cloud.quiz else { return }
        page = quiz.complete ? .score : .quiz
    }
}

/// The report itself, with notes beside the lines they are about.
struct CloudDossierText: View {
    let dossier: CloudDossier
    let legend: CloudLegend?
    @Binding var selected: String?
    /// Made once per dossier and legend, not on every click.
    @State private var page = DossierText.Page()

    private struct Source: Equatable {
        var dossier: CloudDossier
        var legend: CloudLegend?
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                header
                ForEach(page.items) { item in
                    BlockView(block: item.block, text: item.text)
                    ForEach(notes(item.block), id: \.self) { note in
                        Label(note, systemImage: "exclamationmark.bubble")
                            .font(.callout).foregroundStyle(.orange)
                            .padding(8)
                            .background(
                                .orange.opacity(0.08), in: RoundedRectangle(cornerRadius: 6))
                    }
                }
                buildings
                footer
            }
            .textSelection(.enabled)
            .padding(28)
            .frame(maxWidth: 820, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .environment(\.openURL, OpenURLAction(handler: open))
        .onChange(of: Source(dossier: dossier, legend: legend), initial: true) { _, source in
            page = DossierText.Page(
                source.dossier.text, sources: Set(source.dossier.sources.map(\.url)),
                labels: source.dossier.labels.filter { source.legend?.explain($0) != nil })
        }
    }

    /// "Written by Gemini with Google Search and Google Maps (40 searches and pages,
    /// about $4.20). …"
    private var summary: String {
        let tools = dossier.buildings.isEmpty ? "Google Search" : "Google Search and Google Maps"
        let searches =
            "\(dossier.searches) \(dossier.searches == 1 ? "search or page" : "searches and pages")"
        let cost = dossier.cost.map { String(format: ", about $%.2f", $0) } ?? ""
        return "Written by Gemini with \(tools) (\(searches)\(cost)). Labels stay as they were "
            + "sent; click one to see who or what it is."
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(summary).font(.callout).foregroundStyle(.secondary)
            if !dossier.notes.invented.isEmpty {
                Text(
                    "Gemini wrote labels that were never sent: \(dossier.notes.invented.joined(separator: ", ")). Take what it says about them with care."
                )
                .font(.callout).foregroundStyle(.orange)
            }
            if !dossier.notes.altered.isEmpty {
                Text(
                    "Some labels were written another way (\(dossier.notes.altered.joined(separator: ", "))), so they cannot be clicked."
                )
                .font(.callout).foregroundStyle(.orange)
            }
        }
        .padding(.bottom, 6)
    }

    private func notes(_ block: DossierText.Block) -> [String] {
        var notes: [String] = []
        let hidden = dossier.notes.hidden.filter { !$0.alsoNamed && block.lines.contains($0.line) }
        for who in Set(hidden.map(\.who)).sorted() {
            notes.append(
                "This names a possible child, sent only as a label (\(who)). It came from Gemini's research, not from what was sent, and it is kept out of the quiz."
            )
        }
        // A "Spot names" line, however it was written: row, bullet or numbered.
        if let spot = CloudChecks.spotLine(block.text)?.spot,
            let problem = dossier.notes.clues[spot]
        {
            notes.append("\(spot): \(problem)")
        }
        return notes
    }

    /// Google Maps' answers, each followed at once by its Google Maps sources, as Google's
    /// terms for Maps answers ask.
    @ViewBuilder private var buildings: some View {
        if !dossier.buildings.isEmpty {
            Text("Buildings named with Google Maps").font(.title3.weight(.semibold))
                .padding(.top, 18)
            Text(
                "Before writing, Gemini asked Google Maps which building is where your photos were taken on the most days, at your homes and workplaces. The dossier uses these names."
            )
            .font(.callout).foregroundStyle(.secondary)
            ForEach(dossier.buildings, id: \.spot) { building in
                VStack(alignment: .leading, spacing: 3) {
                    Text("\(building.spot): \(building.shown)")
                    ForEach(building.sources, id: \.url) { source in
                        if let url = CloudModel.safeLink(source.url) {
                            Link(source.title, destination: url).font(.callout)
                                .help(url.absoluteString)
                        }
                    }
                    Text(verbatim: "Google Maps").font(.caption).foregroundStyle(.secondary)
                        .lineLimit(1).fixedSize()
                }
                .padding(.vertical, 4)
            }
        }
    }

    @ViewBuilder private var footer: some View {
        if !dossier.sources.isEmpty {
            Text("Sources").font(.title3.weight(.semibold)).padding(.top, 18)
            ForEach(Array(dossier.sources.enumerated()), id: \.offset) { index, source in
                if let url = CloudModel.safeLink(source.url) {
                    Link("\(index + 1). \(source.title)", destination: url)
                        .help(url.absoluteString)
                }
            }
        }
        if !dossier.suggestions.isEmpty {
            Text("Google searches used").font(.headline).padding(.top, 14)
            SearchSuggestionsView(html: dossier.suggestions.joined(separator: "\n"))
                .frame(height: 120)
        }
    }

    private func open(_ url: URL) -> OpenURLAction.Result {
        if url.scheme == DossierText.labelScheme {
            selected = url.absoluteString.replacingOccurrences(
                of: DossierText.labelScheme + ":", with: "")
            return .handled
        }
        let known =
            dossier.sources.contains { $0.url == url.absoluteString }
            || dossier.buildings.contains { $0.sources.contains { $0.url == url.absoluteString } }
        guard CloudModel.safeLink(url.absoluteString) != nil, known else { return .discarded }
        return .systemAction
    }
}

private struct BlockView: View {
    let block: DossierText.Block
    let text: AttributedString

    var body: some View {
        switch block.kind {
        case .heading(let level):
            Text(text)
                .font(
                    level <= 1
                        ? .title.weight(.bold) : level == 2 ? .title2.weight(.semibold) : .headline
                )
                .padding(.top, level <= 2 ? 14 : 6)
        case .paragraph:
            Text(text).font(.body).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
        case .bullet:
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("•")
                Text(text).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, 8)
        case .numbered(let number):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text("\(number).").monospacedDigit()
                Text(text).lineSpacing(3).fixedSize(horizontal: false, vertical: true)
            }
            .padding(.leading, 8)
        case .quote:
            Text(text).italic().foregroundStyle(.secondary).padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(.quaternary).frame(width: 3) }
        case .rule:
            Divider().padding(.vertical, 6)
        case .row:
            Text(text).font(.callout).fixedSize(horizontal: false, vertical: true)
                .padding(.vertical, 2)
        }
    }
}

/// What each label in the dossier stands for, from this Mac only.
struct CloudWhosWho: View {
    let dossier: CloudDossier
    let legend: CloudLegend?
    @Binding var selected: String?

    var body: some View {
        let used = dossier.labels
        let people = (legend?.people ?? []).filter { used.contains($0.label) && !$0.owner }
        let values = (legend?.values ?? [:]).filter { used.contains($0.key) }.sorted {
            $0.key < $1.key
        }
        let places = (legend?.spots ?? []).filter { used.contains($0.id) }
        ScrollViewReader { reader in
            List(selection: $selected) {
                if let selected, let meaning = legend?.explain(selected) {
                    Section("Selected") {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(selected).font(.headline.monospaced())
                            Text(meaning).fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.vertical, 4)
                    }
                }
                if !people.isEmpty {
                    Section("People") {
                        ForEach(people, id: \.label) { person in
                            row(
                                person.label, legend?.explain(person.label) ?? "",
                                note: personNote(person))
                        }
                    }
                }
                if !values.isEmpty {
                    Section("Bank and card numbers") {
                        ForEach(values, id: \.key) { label, value in
                            row(label, value.value, note: value.description)
                        }
                    }
                }
                if !places.isEmpty {
                    Section("Places") {
                        ForEach(places) { place in
                            row(
                                place.id, legend?.explain(place.id) ?? "",
                                note: place.exact ? "sent exact" : "sent as the area only")
                        }
                    }
                }
            }
            .listStyle(.sidebar)
            .onChange(of: selected) { _, label in
                if let label { withAnimation { reader.scrollTo(label, anchor: .center) } }
            }
        }
        .safeAreaInset(edge: .top) {
            Text("Who's who").font(.headline).frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.top, 12)
        }
    }

    private func personNote(_ person: CloudLegend.Person) -> String {
        if person.label == legend?.unclear { return "unclear who" }
        if person.possibleChild { return "possibly under 18" }
        return "sent as a label only"
    }

    private func row(_ label: String, _ meaning: String, note: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(alignment: .firstTextBaseline) {
                Text(label).font(.callout.monospaced()).foregroundStyle(.secondary)
                Text(meaning).lineLimit(2)
            }
            if let note { Text(note).font(.caption).foregroundStyle(.tertiary) }
        }
        .tag(label)
        .id(label)
    }
}

/// Google's search links, as Google sent them, with scripts off and nothing loaded from
/// the network. A click opens Google Search in the owner's browser.
struct SearchSuggestionsView: NSViewRepresentable {
    let html: String

    static func page(_ html: String) -> String {
        "<!doctype html><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:\">"
            + "<body style=\"margin:0;background:transparent\">" + html + "</body>"
    }

    /// Only Google Search pages, and only over https.
    static func allowed(_ url: URL?) -> Bool {
        guard let url, url.scheme == "https", url.host == "www.google.com" else { return false }
        return url.path == "/search"
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.websiteDataStore = .nonPersistent()
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = context.coordinator
        view.uiDelegate = context.coordinator
        view.loadHTMLString(Self.page(html), baseURL: nil)
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {}

    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate {
        func webView(
            _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            if action.navigationType == .other, action.request.url?.absoluteString == "about:blank"
            {
                decisionHandler(.allow)
                return
            }
            if action.navigationType == .linkActivated,
                SearchSuggestionsView.allowed(action.request.url)
            {
                NSWorkspace.shared.open(action.request.url!)
            }
            decisionHandler(.cancel)
        }

        func webView(
            _ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration,
            for action: WKNavigationAction, windowFeatures: WKWindowFeatures
        ) -> WKWebView? {
            if SearchSuggestionsView.allowed(action.request.url) {
                NSWorkspace.shared.open(action.request.url!)
            }
            return nil
        }
    }
}
