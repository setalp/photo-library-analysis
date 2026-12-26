import AppKit
import SwiftUI

/// The finish screen's offer of an AI dossier, in each of its states.
struct CloudFinishCard: View {
    @ObservedObject var cloud: CloudModel
    let localReport: URL
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(spacing: 12) {
            Text("Your local report is ready").font(.title3.weight(.semibold))
            switch cloud.stage {
            case .hidden:
                EmptyView()
            case .needsKey:
                // Not when one is already being written and only waits for the key.
                if cloud.keyReason == nil {
                    Text(
                        "Next, Gemini can research and write a longer dossier about you, then quiz you on it. It uses your own Gemini key. No photo leaves this Mac."
                    )
                    .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    .frame(maxWidth: 440)
                }
            case .ready:
                Button("Continue") { openWindow(id: "cloud-setup") }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                    .keyboardShortcut(.defaultAction)
            case .running:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(cloud.progressText)
                }
                Button("Show") { openWindow(id: "cloud-dossier") }
                    .buttonStyle(.borderedProminent).controlSize(.large)
            case .dossier, .quiz, .scored:
                Button(openTitle) { openWindow(id: "cloud-dossier") }
                    .buttonStyle(.borderedProminent).controlSize(.large)
                    .keyboardShortcut(.defaultAction)
                if case .quiz(let answered, let total) = cloud.stage {
                    Text(
                        answered == 0
                            ? "Your quiz is ready too" : "\(answered) of \(total) answered"
                    )
                    .font(.caption).foregroundStyle(.secondary)
                }
            }
            // Asked in the dossier window, which may be closed when the question comes up.
            if let question = cloud.payAgain {
                Text(question.message).font(.caption).multilineTextAlignment(.center)
                    .frame(maxWidth: 440)
                Button("Show") { openWindow(id: "cloud-dossier") }
            }
            // Also after a dossier exists, so a key Google refuses can be replaced.
            if cloud.stage != .hidden && !cloud.running && cloud.asksForKey {
                if cloud.leftAtGoogle > 0 && cloud.keyReason == nil {
                    Text(
                        "Google still stores \(cloud.leftAtGoogle) \(cloud.leftAtGoogle == 1 ? "request" : "requests"). Enter the key used for them to delete them."
                    )
                    .font(.caption).foregroundStyle(.secondary)
                }
                CloudKeyRow(cloud: cloud) {
                    if cloud.stage == .ready { openWindow(id: "cloud-setup") }
                }
            }
            if let notice = cloud.notice {
                Text(notice).font(.caption).foregroundStyle(.orange)
                    .multilineTextAlignment(.center).frame(maxWidth: 440)
            }
            Button("View local report") { openWindow(id: "connected-profile", value: localReport) }
                .buttonStyle(.link).controlSize(.small)
        }
    }

    private var openTitle: String {
        switch cloud.stage {
        case .quiz(let answered, _) where answered > 0: "Continue the quiz"
        case .scored: "See my score"
        default: "Open my dossier"
        }
    }
}

/// A field for the Gemini key, checked with a tiny request before it is used, or a note that
/// the app has it until it quits.
struct CloudKeyRow: View {
    @ObservedObject var cloud: CloudModel
    var accepted: () -> Void = {}
    @State private var key = ""

    var body: some View {
        if cloud.hasKey {
            HStack(spacing: 6) {
                Text("Gemini key entered. It is not saved, so the app asks again after you quit.")
                Button("Use another key") { cloud.forgetKey() }.buttonStyle(.link)
            }
            .font(.caption).foregroundStyle(.secondary)
        } else {
            if let reason = cloud.keyReason { Text(reason).font(.callout) }
            HStack {
                SecureField("Gemini API key", text: $key)
                    .textFieldStyle(.roundedBorder).frame(width: 300)
                    .onSubmit(use)
                Button("Continue", action: use)
                    .buttonStyle(.borderedProminent)
                    .disabled(!canUse)
            }
            .controlSize(.large)
            if cloud.activity == .checkingKey {
                ProgressView("Checking the key with a tiny request…").controlSize(.small)
            }
        }
    }

    private var canUse: Bool { !key.isEmpty && cloud.activity == nil }

    private func use() {
        // Return in the field skips the button, and with it the button's disabled state.
        guard canUse else { return }
        let typed = key
        Task {
            if await cloud.useKey(typed) {
                key = ""
                accepted()
            }
        }
    }
}

/// Shown in a dossier window while the run on screen has no AI dossier on offer.
struct CloudNotOffered: View {
    var body: some View {
        ContentUnavailableView(
            "No AI dossier for this run", systemImage: "doc.text.magnifyingglass",
            description: Text("It is offered for a finished run whose owner is known."))
    }
}

/// What is sent and what it costs, the exact text a click away, and the paid step. The
/// Gemini key is the only thing asked for.
struct CloudSetupView: View {
    @ObservedObject var cloud: CloudModel
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var showingText = false

    var body: some View {
        VStack(spacing: 0) {
            if cloud.stage == .hidden {
                CloudNotOffered()
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) {
                        header
                        googleSection
                        section("Your Gemini key") { CloudKeyRow(cloud: cloud) }
                    }
                    .padding(24)
                    .frame(maxWidth: 820, alignment: .leading)
                    .frame(maxWidth: .infinity)
                }
                Divider()
                footer.padding(.horizontal, 24).padding(.vertical, 14)
            }
        }
        .frame(minWidth: 640, minHeight: 520)
        .disabled(cloud.running)
        .task(id: cloud.offered ? cloud.run : nil) {
            if !cloud.previewCurrent && cloud.activity == nil { await cloud.build() }
        }
        .sheet(isPresented: $showingText) { CloudPreviewSheet(cloud: cloud) }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Create your AI dossier").font(.title2.weight(.semibold))
            Text(
                "Gemini reads a text version of your report, researches you on the web, and writes a long dossier about you, then quizzes you on it. All it needs is your Gemini key."
            )
            .foregroundStyle(.secondary)
        }
    }

    private var googleSection: some View {
        section("What goes to Google") {
            VStack(alignment: .leading, spacing: 6) {
                ForEach(Self.promises, id: \.self) { line in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("•")
                        Text(line).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .font(.callout)
            Text(
                "Cost: about \(cloud.totalPrice) in all: \(cloud.dossierPrice) for the dossier, including the Google Maps and research requests (about $0.25 for each person researched, you included), and \(CloudModel.quizPrice) for the quiz, which is written as soon as the dossier is done. Both are billed to the Google project your key belongs to. Check its balance first: a long job can run past a small prepaid balance."
            )
            .font(.callout.weight(.medium))
            if let preview = cloud.preview {
                Text(Self.size(preview.text)).font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    static func size(_ text: String) -> String {
        "The text is \(text.count.formatted()) characters, about "
            + "\((text.utf8.count / 4).formatted()) tokens."
    }

    static let promises = [
        "Text only. No photo, face crop or thumbnail ever leaves this Mac.",
        "Everything else in the text is sent as written: the names you gave people, children included, ID numbers, phone numbers, email and street addresses, usernames, links, every place exactly, schools included, and the camera and phone models your photos name. The only exception: bank and card numbers become labels such as BANK-01 and CARD-01; one in an unusual format can still slip through. People you left unnamed are not in the text.",
        "You are researched on the web first, in a request that sends your name and its earlier versions, usernames made from it, the areas and years of your homes, workplaces and long stays, and the adults you named who are often pictured together. Adults you named with a full name are researched too, their public profiles and social pages included, to fill gaps in your own story: up to 40, those in most of your photos, each in a request of its own, and a second one if a page about them is found, that sends your name, theirs, the years and areas they appear in your photos, who they are pictured with, and your own research request with its answer. The dossier can research more of them, possible children only lightly, and names from your documents only when they seem to matter. Others aren't researched.",
        "The dossier always includes reasoned guesses about your income, religion, politics, sexuality, health, and ethnicity or caste. About others, only your partner's and parents' work and income, for your household's finances, and never anyone's address or contact details.",
        "First, Google Maps is asked which building is at up to 20 homes and workplaces, those with the most days: each of those requests sends that place's position, to about a metre, its dates and the names your offline map has around it.",
        "Once the dossier is written, it is sent back to Gemini with the same text, to write your quiz.",
        "Google keeps each request for up to 55 days; the app deletes it as soon as its answer is saved. If that fails, it tries again while it has your key, or when you next enter the same key. Searches are kept for 30 days and a copy for abuse checks for 55 days; those can't be deleted.",
        "Google's terms bar using other people's personal data without the consent the law requires. Other people's names are sent, and named people are researched.",
    ]

    private var footer: some View {
        HStack(spacing: 12) {
            if let notice = cloud.notice {
                Text(notice).font(.caption).foregroundStyle(.orange).lineLimit(3)
            } else if let waiting {
                Text(waiting).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if cloud.activity == .building {
                ProgressView().controlSize(.small)
            }
            Button("See exactly what will be sent…") {
                Task {
                    if !cloud.previewCurrent { await cloud.build() }
                    if cloud.previewCurrent { showingText = true }
                }
            }
            .controlSize(.large)
            .disabled(cloud.activity != nil)
            Button("Create my dossier and quiz · about \(cloud.totalPrice)", action: create)
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .keyboardShortcut(.defaultAction)
                .disabled(waiting != nil || cloud.activity != nil)
        }
    }

    /// Why Create can't be pressed yet, if it can't.
    private var waiting: String? {
        if cloud.dossier != nil {
            return "This run has an AI dossier; Create again in its window replaces it."
        }
        if cloud.busyElsewhere {
            return "Another run's AI dossier is being made; this one can start once it ends."
        }
        if !cloud.hasKey { return "Add your Gemini key first." }
        if cloud.activity == .building {
            return "Reading your report; on a large library this takes a minute or two…"
        }
        return nil
    }

    /// The paid go-ahead: the text is made again first if the day has changed since.
    private func create() {
        Task {
            if !cloud.previewCurrent { await cloud.build() }
            cloud.createDossier()
            if cloud.running {
                dismissWindow(id: "cloud-setup")
                openWindow(id: "cloud-dossier")
            }
        }
    }

    private func section<Content: View>(_ title: String, @ViewBuilder content: () -> Content)
        -> some View
    {
        VStack(alignment: .leading, spacing: 10) {
            Text(title).font(.headline)
            content()
        }
    }
}

/// The whole request, word for word, only to look at.
struct CloudPreviewSheet: View {
    @ObservedObject var cloud: CloudModel
    @Environment(\.dismiss) private var dismiss

    /// Each Google Maps request as sent: the position it searches around, then its text.
    static func buildingText(_ requests: [CloudBuildings.Request]) -> String {
        requests.map {
            "Position: \(String(format: "%.5f, %.5f", $0.latitude, $0.longitude))\n\($0.input)"
        }
        .joined(separator: "\n\n")
    }

    /// Each research request as sent, with the second one sent if the first finds a page.
    static func researchText(_ requests: [CloudResearch.Request]) -> String {
        requests.map { request in
            request.input
                + (request.more.map {
                    "\n\n[Sent next, with the answer to the above, only if a page about "
                        + "\(request.name) is found:]\n\n\($0)"
                } ?? "")
        }
        .joined(separator: "\n\n────────\n\n")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Exactly what will be sent").font(.title3.weight(.semibold))
            Text(
                "This is the dossier request to Google, word for word: Gemini's instructions, then your evidence. Nothing is added to it afterwards."
            )
            .foregroundStyle(.secondary)
            if let buildings = cloud.preview?.buildings, !buildings.isEmpty {
                DisclosureGroup(
                    "Sent first: \(buildings.count) Google Maps \(buildings.count == 1 ? "request" : "requests"), one per home and workplace"
                ) {
                    PlainTextView(text: Self.buildingText(buildings))
                        .frame(minHeight: 160)
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(.quaternary))
                }
            }
            if let research = cloud.preview?.research, !research.isEmpty {
                DisclosureGroup(
                    "Then: \(research.count) web research \(research.count == 1 ? "request" : "requests"), about you and each person you named who may be researched"
                ) {
                    PlainTextView(text: Self.researchText(research))
                        .frame(minHeight: 160)
                        .overlay(RoundedRectangle(cornerRadius: 6).stroke(.quaternary))
                }
            }
            if cloud.preview.map({ !$0.buildings.isEmpty || !$0.research.isEmpty }) == true {
                Text(
                    "Gemini reads these answers as the start of the same conversation as the dossier. Your own research goes first, and its request and answer are sent again before each other person's. Where research finds a page about someone, a second request asks for the rest of their story; where it finds none, the app adds not to search for them again."
                )
                .font(.caption).foregroundStyle(.secondary)
            }
            Text(
                "Once the dossier is back, the quiz is a request of its own: the evidence below again, the dossier, and instructions to write \(CloudChecks.asked) statements. If too few pass the app's checks, one more request asks for replacements."
            )
            .font(.caption).foregroundStyle(.secondary)
            PlainTextView(text: cloud.preview?.text ?? "")
                .frame(minHeight: 300, idealHeight: 420)
                .overlay(RoundedRectangle(cornerRadius: 6).stroke(.quaternary))
            HStack {
                if let preview = cloud.preview {
                    Text(CloudSetupView.size(preview.text)).font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button("Close") { dismiss() }.keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        // Grows with the Google Maps list open, so the button stays in view.
        .frame(minWidth: 760, idealWidth: 760, minHeight: 620, idealHeight: 760)
    }
}

/// Long plain text, selectable and fast.
struct PlainTextView: NSViewRepresentable {
    let text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSTextView.scrollableTextView()
        if let view = scroll.documentView as? NSTextView {
            view.isEditable = false
            view.isSelectable = true
            view.isRichText = false
            view.textContainerInset = NSSize(width: 10, height: 10)
            set(view)
        }
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        if let view = scroll.documentView as? NSTextView, view.string != text { set(view) }
    }

    private func set(_ view: NSTextView) {
        view.string = text
        view.font = .monospacedSystemFont(ofSize: 11, weight: .regular)
        view.textColor = .textColor
    }
}
