import Combine
import Foundation

// MARK: What the engine gives the app. These stay on this Mac.

/// A place in the pack, from its private legend.
struct CloudPlace: Decodable, Identifiable, Equatable, Sendable {
    var id: String
    var kind: String
    var town: String?
    var local: String?
}

/// What each label in the pack stands for. Written by the engine beside the pack; never
/// sent.
struct CloudLegend: Decodable, Equatable, Sendable {
    struct Value: Decodable, Equatable, Sendable {
        var value: String
        var description: String?
    }
    /// The owner. Everyone else in the pack is there by name; legends from earlier versions
    /// also list people sent as labels such as P-03, and still read.
    struct Person: Decodable, Equatable, Sendable {
        var label: String
        var name: String?
        var owner: Bool
    }
    var values: [String: Value]
    var people: [Person]
    var spots: [CloudPlace]

    /// What the owner is called, so statements about them are not counted as about
    /// someone else.
    var ownerNames: [String] {
        people.filter(\.owner).flatMap { [$0.label, $0.name].compactMap { $0 } }
    }

    /// A label's meaning in a few words, or nil for one the pack never had.
    func explain(_ label: String) -> String? {
        if let person = people.first(where: { $0.label == label }) {
            return person.name ?? "someone"
        }
        if let value = values[label] {
            return value.description.map { "\(value.value) (\($0))" } ?? value.value
        }
        if let spot = spots.first(where: { $0.id == label }) {
            let near = spot.town.map { "near \($0)" } ?? "an unnamed area"
            return spot.local.map { "\($0), \(near)" } ?? "a \(spot.kind) \(near)"
        }
        return nil
    }

    /// Every label it knows replaced by its name or value, for the quiz: it has no search
    /// results beside it, so names may be filled in.
    func fill(_ text: String) -> String {
        let range = NSRange(text.startIndex..., in: text)
        var out = text
        for match in CloudChecks.label.matches(in: text, range: range).reversed() {
            guard let found = Range(match.range, in: text),
                let meaning = filled(String(text[found])),
                let target = Range(match.range, in: out)
            else { continue }
            out.replaceSubrange(target, with: meaning)
        }
        return out
    }
    private func filled(_ label: String) -> String? {
        if let person = people.first(where: { $0.label == label }) { return person.name }
        if let value = values[label] { return value.value }
        if let spot = spots.first(where: { $0.id == label }) {
            return spot.local ?? spot.town.map { "a place near \($0)" }
        }
        return nil
    }
}

// MARK: Buildings

/// The engine's requests that ask Google Maps for the building at each home and workplace.
/// Each holds that place's position; the file stays on this Mac.
struct CloudBuildings: Decodable, Sendable {
    struct Request: Decodable, Equatable, Sendable {
        var spot: String
        var latitude: Double
        var longitude: Double
        var input: String
    }
    var spots: [Request]

    /// One question Google Maps answered, for the dossier's conversation history.
    struct Answer: Equatable, Sendable {
        var asked: String
        var answered: String
    }

    static func read(_ file: URL) -> [Request] {
        guard let data = try? Data(contentsOf: file) else { return [] }
        return (try? JSONDecoder().decode(CloudBuildings.self, from: data))?.spots ?? []
    }
}

/// The engine's web research requests: one about the owner, then one per person the owner
/// named, most days first, sent after the Google Maps requests and before the dossier, the same
/// way: each answer reaches the dossier as an earlier turn of its conversation.
struct CloudResearch: Decodable, Sendable {
    struct Request: Decodable, Equatable, Sendable {
        /// R00 for the owner, then R01 and so on.
        var id: String
        var name: String
        var input: String
        /// Missing in a file written before the owner had a request of their own.
        var owner: Bool?
        /// The second look, sent in the same conversation once a page about them is found.
        /// Missing for the owner, and in a file written before there was one.
        var more: String?
        /// The second look's own place in the job list and the run's folder.
        var moreID: String { id + "-more" }
    }
    var people: [Request]

    /// The answer found no page about the person.
    static func nothingFits(_ answer: String) -> Bool {
        let first = answer.split(whereSeparator: \.isNewline).first?.lowercased() ?? ""
        return first.contains("no page fits")
    }

    /// An answer as the dossier's conversation carries it. One that found no page about the
    /// person says so in full, so the dossier does not look again and take someone else of
    /// the same name for them. The owner's stays as it came: the dossier researches them on.
    static func told(_ answer: String, about request: Request) -> String {
        guard request.owner != true, nothingFits(answer) else { return answer }
        return "Match: no page fits. Nothing on the web is known to be about "
            + "\(request.name): do not search for them again, and write about them only from "
            + "the evidence."
    }

    static func read(_ file: URL) -> [Request] {
        guard let data = try? Data(contentsOf: file) else { return [] }
        return (try? JSONDecoder().decode(CloudResearch.self, from: data))?.people ?? []
    }
}

// MARK: Results

struct CloudDossier: Equatable, Sendable {
    var text: String
    /// The labels in `text`, found once.
    var labels: Set<String>
    var sources: [GeminiInteraction.Source]
    /// What Google Maps named at each home and workplace before the dossier, each with its
    /// Google Maps sources, which must be shown right after it.
    var buildings: [Building] = []
    /// Google's search links, as the HTML Google sent. Shown with scripts off.
    var suggestions: [String]
    var searches: Int
    var cost: Double?
    var notes: Notes

    struct Building: Equatable, Sendable {
        var spot: String
        /// Gemini's one line: "S001 | building | runner-up | street | neighbourhood
        /// | city | how sure | why". An answer saved before runner-ups has none.
        var text: String
        var sources: [GeminiInteraction.Source]

        /// "Edifício Aurora, Rua Nova, Boavista, Porto (high: why; runner-up:
        /// Casa Azul)", or the line as written when it is not in that shape.
        var shown: String {
            let parts = text.split(separator: "|", omittingEmptySubsequences: false).map {
                $0.trimmingCharacters(in: .whitespacesAndNewlines.union(.init(charactersIn: "*")))
            }
            guard parts.count == 7 || parts.count == 8, parts[0] == spot else { return text }
            let named = { (part: String) in !part.isEmpty && part.lowercased() != "none" }
            let runnerUp = parts.count == 8 ? parts[2] : ""
            let rest = Array(parts.dropFirst(parts.count == 8 ? 3 : 2))
            let place = ([parts[1]] + rest[0...2]).filter(named)
            let sure = rest[3].replacingOccurrences(
                of: #"^how sure:\s*"#, with: "", options: [.regularExpression, .caseInsensitive])
            let name = place.isEmpty ? "no named building" : place.joined(separator: ", ")
            let why = named(runnerUp) ? "\(rest[4]); runner-up: \(runnerUp)" : rest[4]
            return "\(name) (\(sure): \(why))"
        }
    }

    struct Notes: Codable, Equatable, Sendable {
        var invented: [String]
        var altered: [String]
    }
}

struct CloudQuiz: Codable, Equatable, Sendable {
    enum Answer: String, Codable, CaseIterable, Sendable {
        case yes = "true"
        case no = "false"
        case unsure
    }
    var statements: [CloudChecks.Statement]
    var answers: [Answer?]
    /// Left out after one request for replacements, so the score is out of fewer.
    var dropped: Int
    static let pageSize = 5

    init(statements: [CloudChecks.Statement], dropped: Int) {
        self.statements = statements
        self.answers = Array(repeating: nil, count: statements.count)
        self.dropped = dropped
    }

    var answered: Int { answers.compactMap { $0 }.count }
    var complete: Bool { answered == statements.count }
    var pages: Int { max(1, (statements.count + Self.pageSize - 1) / Self.pageSize) }
    func count(_ answer: Answer) -> Int { answers.filter { $0 == answer }.count }
    /// Where to pick up: the first page with a statement still to answer.
    var resumePage: Int {
        (answers.firstIndex { $0 == nil } ?? 0) / Self.pageSize
    }
    /// True, false and not sure by a statement field such as its topic or type.
    func breakdown(_ field: (CloudChecks.Statement) -> String) -> [(String, [Answer: Int])] {
        var groups: [String: [Answer: Int]] = [:]
        for (row, answer) in zip(statements, answers) {
            guard let answer else { continue }
            groups[field(row), default: [:]][answer, default: 0] += 1
        }
        return groups.sorted { $0.key < $1.key }
    }
}

// MARK: The model

/// The optional Gemini dossier and quiz for one finished run. Owned by the app, not a
/// window, so closing a window never stops a paid job, and quitting picks it up again.
@MainActor final class CloudModel: ObservableObject {
    enum Activity: Equatable, Sendable {
        case checkingKey
        case building
        /// Google Maps naming the buildings at homes and workplaces, before the dossier.
        case naming(done: Int, of: Int)
        /// Researching the people the owner named, after the buildings.
        case researching(done: Int, of: Int)
        case sending(CloudJob.Kind)
        case waiting(CloudJob.Kind, minutes: Int, connected: Bool)

        /// What the finish card and the dossier window say while a job runs.
        var progressText: String {
            let writing = { (kind: CloudJob.Kind) in
                kind == .dossier
                    ? "Gemini is researching and writing your dossier"
                    : "Your dossier is done. Gemini is writing your quiz"
            }
            switch self {
            case .naming(let done, let of):
                return "Google Maps is naming the buildings at your homes and workplaces · "
                    + "\(done) of \(of)"
            case .researching(let done, let of):
                return "Gemini is researching you and the people you named · \(done) of \(of)"
            case .waiting(let kind, let minutes, _): return "\(writing(kind)) · \(minutes) min"
            case .sending(let kind): return writing(kind)
            default: return writing(.dossier)
            }
        }

        /// The job a running activity is about; Google Maps' naming is part of the dossier's.
        var kind: CloudJob.Kind? {
            switch self {
            case .sending(let kind), .waiting(let kind, _, _): kind
            case .naming, .researching: .dossier
            default: nil
            }
        }
    }
    /// What the finish screen offers.
    enum Stage: Equatable, Sendable {
        case hidden
        case needsKey
        case ready
        case running(CloudJob.Kind)
        case dossier
        case quiz(answered: Int, of: Int)
        case scored
    }
    /// A dossier or statements request may be paid for again only when the owner says so.
    struct PayAgain: Identifiable, Equatable, Sendable {
        var id = UUID()
        /// Answered only while this run is on screen.
        var run: URL
        var kind: CloudJob.Kind
        var message: String
    }
    struct Preview: Equatable, Sendable {
        /// Exactly what the dossier request sends.
        var text: String
        /// The Google Maps requests sent first, one per home and workplace.
        var buildings: [CloudBuildings.Request] = []
        /// The web research requests sent next: the owner's, then one per person they named.
        var research: [CloudResearch.Request] = []
        /// The file the engine read to make it.
        var file: Data
        var legend: CloudLegend
    }

    @Published private(set) var run: URL?
    @Published private(set) var offered = false
    /// The owner's Gemini key, in memory only until the app quits: never saved, so each launch
    /// asks for it again.
    @Published private var key: String?
    var hasKey: Bool { key != nil }
    /// What goes on once the key is entered: a job left at Google by an earlier launch, or a
    /// step the owner asked for.
    @Published private var pending: Pending?
    private struct Pending {
        let run: URL
        let kind: CloudJob.Kind
        let mayPayAgain: Bool
        let resume: Bool
        let body: Data?
    }
    /// Why the key is asked for, while something waits for it.
    var keyReason: String? {
        guard let pending else { return nil }
        let what = pending.kind == .dossier ? "your dossier" : "your quiz"
        return pending.resume
            ? "Enter your Gemini key to pick up \(what), already sent to Google."
            : "Enter your Gemini key to go on with \(what)."
    }
    /// The owner let go of the key to enter another.
    @Published private var keyForgotten = false
    /// Ended requests whose copies Google still stores, counted while there is no key to
    /// delete them with.
    @Published private(set) var leftAtGoogle = 0
    /// Whether the finish card shows the key or its field: not for a finished dossier opened
    /// later, which needs no key, unless something waits for one.
    var asksForKey: Bool {
        dossier == nil || hasKey || keyForgotten || keyReason != nil || leftAtGoogle > 0
    }
    @Published private(set) var activity: Activity?
    @Published var notice: String?
    @Published var payAgain: PayAgain?
    @Published private(set) var preview: Preview?
    @Published private(set) var legend: CloudLegend?
    @Published private(set) var dossier: CloudDossier?
    @Published private(set) var quiz: CloudQuiz?
    /// The dossier came back with no text, which is how Google's filter blocks.
    @Published private(set) var blocked = false
    /// False once the job has ended at Google and only its result is saved.
    @Published private var atGoogle = false
    /// What the job holding the task slot was started for.
    @Published private var taskKind: CloudJob.Kind?
    /// The run whose job holds the one task slot, which all runs share.
    @Published private var taskRun: URL?

    let engine: any EngineCalling
    let gemini: GeminiClient
    let jobs: CloudJobList
    var clock: any CloudClock = SystemClock()
    var pollSeconds = 15.0
    var today: () -> Date = { Date() }
    private var task: Task<Void, Never>?
    private let leaving = Flag()

    /// Set once, read from any thread.
    private final class Flag: @unchecked Sendable {
        private let lock = NSLock()
        private var set = false
        var value: Bool { lock.withLock { set } }
        func raise() { lock.withLock { set = true } }
    }

    init(
        engine: any EngineCalling, gemini: GeminiClient = GeminiClient(),
        jobs: CloudJobList = CloudJobList()
    ) {
        self.engine = engine
        self.gemini = gemini
        self.jobs = jobs
    }

    /// Current while the engine would be told exactly what it was told for the preview.
    var previewCurrent: Bool {
        guard let preview, let file = try? choicesFile() else { return false }
        return preview.file == file
    }
    var running: Bool { task != nil && taskRun == run }
    /// Stop is offered for the quiz only. Once the pack is sent, its Google Maps, research
    /// and dossier requests all run to the end, so no stopped run is left with a request
    /// that a later showing would carry on without asking.
    var stoppable: Bool { atGoogle && [.statements, .replacements].contains(taskKind) }
    /// Another run's job holds the task slot: this run sends nothing until it ends.
    var busyElsewhere: Bool { task != nil && taskRun != run }
    /// What a running job shows; `activity` may be unset for a moment between updates.
    var progressText: String { (activity ?? .sending(.dossier)).progressText }

    /// What a dossier costs with its Google Maps and research requests, in whole dollars,
    /// from what fresh runs cost at Gemini's prices: the dossier itself about $3–5.50, each
    /// Google Maps request about $0.05–0.08 and each person researched about $0.15–0.35:
    /// the least for someone with no page, the most for one looked at twice.
    nonisolated static func dossierCost(buildings: Int, research: Int) -> (low: Int, high: Int) {
        let low = 3 + 0.05 * Double(buildings) + 0.15 * Double(research)
        let high = 5.5 + 0.08 * Double(buildings) + 0.35 * Double(research)
        return (Int(low.rounded(.down)), Int(high.rounded(.up)))
    }
    nonisolated static func dossierPrice(buildings: Int, research: Int) -> String {
        let cost = dossierCost(buildings: buildings, research: research)
        return "$\(cost.low)–\(cost.high)"
    }
    /// Before the text is made: from no one researched up to the engine's ceilings of 20
    /// Google Maps requests, the owner and 40 people.
    nonisolated static let dossierPriceRange =
        "$\(dossierCost(buildings: 0, research: 0).low)–\(dossierCost(buildings: 20, research: 41).high)"
    nonisolated static let quizCost = (low: 1, high: 4)
    nonisolated static let quizPrice = "$\(quizCost.low)–\(quizCost.high)"
    /// What the one click costs: the dossier and the quiz written after it.
    var totalPrice: String {
        let dossier = Self.dossierCost(
            buildings: preview?.buildings.count ?? 0, research: preview?.research.count ?? 0)
        let most = preview == nil ? Self.dossierCost(buildings: 20, research: 41) : dossier
        return "$\(dossier.low + Self.quizCost.low)–\(most.high + Self.quizCost.high)"
    }
    /// The price for this run's text once it is made, else the range.
    var dossierPrice: String {
        preview.map {
            Self.dossierPrice(buildings: $0.buildings.count, research: $0.research.count)
        } ?? Self.dossierPriceRange
    }

    var stage: Stage {
        guard offered, run != nil else { return .hidden }
        if running { return .running(activity?.kind ?? .dossier) }
        if let quiz {
            return quiz.complete
                ? .scored : .quiz(answered: quiz.answered, of: quiz.statements.count)
        }
        if dossier != nil { return .dossier }
        return hasKey ? .ready : .needsKey
    }

    // MARK: Run

    /// Called when the app shows a run, and again once its report status is known. A job
    /// left running by an earlier launch is picked up again.
    func prepare(run: URL?, offered: Bool) {
        if run?.standardizedFileURL != self.run {
            self.run = run?.standardizedFileURL
            preview = nil
            legend = nil
            dossier = nil
            quiz = nil
            blocked = false
            notice = nil
            payAgain = nil
            pending = nil
            activity = running ? activity : nil
        }
        self.offered = offered && run != nil
        guard self.offered else { return }
        // First, so nothing below keeps a failed delete from being tried again.
        cleanUpLater()
        leftAtGoogle =
            hasKey
            ? 0
            : jobs.all().filter {
                $0.id != nil && !$0.deletedAtGoogle && $0.state != .running
                    && today().timeIntervalSince($0.started) < 55 * 86_400
            }.count
        legend = try? decode(CloudLegend.self, sentFile("legend.json"))
        loadDossier()
        quiz = try? JSONDecoder().decode(CloudQuiz.self, from: Data(contentsOf: file("quiz.json")))
        resume()
    }

    /// Picks up what this run left waiting: Google Maps requests sent before a dossier, a job
    /// still running at Google, a request that may have started, or statements still to
    /// check. Called when the run is shown, when the key is entered, and when another run's job
    /// frees the task slot; not while something already waits for the key.
    private func resume() {
        guard offered, let run, task == nil, pending == nil, !leaving.value else { return }
        // Quit while Google Maps was naming buildings or people were being researched: carry
        // on, then send the dossier. A request older than the last dossier try is not one it
        // waits for, nor one whose start was lost, which was left out.
        let lastDossier = jobs.current(run: run, kind: .dossier)
        if lastDossier?.state != .running,
            let naming = jobs.all().first(where: { job in
                job.run == run.path && [.building, .research].contains(job.kind)
                    && !job.replaced && job.state == .running
                    && lastDossier.map { job.started >= $0.started } ?? true
            })
        {
            // Asked after an earlier dossier try means the owner said to try again.
            start(.dossier, mayPayAgain: lastDossier.map { naming.started >= $0.started } ?? false)
            return
        }
        for kind in [CloudJob.Kind.dossier, .statements, .replacements] {
            guard let job = jobs.current(run: run, kind: kind) else { continue }
            if job.state == .running {
                start(kind, mayPayAgain: false, resume: true)
                return
            }
            if job.state == .starting && kind == .replacements {
                settleStatements()
                return
            }
            if job.state == .starting {
                payAgain = PayAgain(
                    run: run, kind: kind,
                    message: CloudJobProblem.mayHaveBeenCharged.errorDescription!)
                return
            }
        }
        if dossier != nil && quiz == nil, jobs.current(run: run, kind: .statements)?.state == .done
        {
            settleStatements()
        } else if dossier != nil && quiz == nil, let lastDossier,
            FileManager.default.fileExists(atPath: quizWanted.path),
            // In the list's order, oldest first: saved times are too coarse to compare.
            !jobs.all().drop(while: { $0.ref != lastDossier.ref }).contains(where: {
                $0.run == run.path && $0.kind == .statements
            })
        {
            // The dossier is back and its quiz was never sent. Once it was, whatever became of
            // it, another try is the owner's to ask for.
            start(.statements, mayPayAgain: false)
        }
    }

    // MARK: Key

    /// Checks the key with a tiny request holding no personal data, keeps it until the app
    /// quits, and goes on with what waited for it.
    @discardableResult func useKey(_ typed: String) async -> Bool {
        activity = .checkingKey
        do {
            let checked = try GeminiKey.check(typed)
            try await gemini.checkKey(checked)
            key = checked
            keyForgotten = false
            leftAtGoogle = 0
        } catch {
            activity = nil
            notice = error.localizedDescription
            return false
        }
        activity = nil
        notice = nil
        cleanUpLater()
        let waiting = pending
        pending = nil
        if let waiting, waiting.run == run {
            start(
                waiting.kind, mayPayAgain: waiting.mayPayAgain, resume: waiting.resume,
                body: waiting.body)
        } else {
            resume()
        }
        return true
    }

    /// Only the key a request was sent with can delete Google's copy, so the owner is told
    /// what is left that only the forgotten key can delete.
    func forgetKey() {
        guard let old = key else { return }
        key = nil
        keyForgotten = true
        let hash = CloudJob.keyHash(old)
        let left = jobs.all().filter { $0.keyHash == hash && $0.id != nil && !$0.deletedAtGoogle }
        guard !left.isEmpty else { return }
        notice =
            "Google still stores \(left.count) \(left.count == 1 ? "request" : "requests") sent "
            + "with that key, and only that key can delete them. Add it again to have them "
            + "deleted; otherwise Google deletes them after 55 days."
    }

    // MARK: Setup

    /// The private file the engine reads: only the day the pack is for, as ages are worked
    /// out from it.
    nonisolated static func choicesFile(today: Date) throws -> Data {
        let day = DateFormatter()
        day.calendar = Calendar(identifier: .gregorian)
        day.locale = Locale(identifier: "en_US_POSIX")
        day.dateFormat = "yyyy-MM-dd"
        return try JSONSerialization.data(withJSONObject: ["today": day.string(from: today)])
    }
    func choicesFile() throws -> Data { try Self.choicesFile(today: today()) }

    /// Builds the pack; what it writes is exactly what is sent. Refused, saying so, while
    /// another copy of the app works on the run.
    func build() async {
        guard let run, offered, activity == nil, !running, let lock = lockRun(run) else { return }
        defer { withExtendedLifetime(lock) {} }
        activity = .building
        defer { activity = nil }
        do {
            let used = try choicesFile()
            let folder = try cloudFolder(run).appendingPathComponent("preview", isDirectory: true)
            try? FileManager.default.removeItem(at: folder)
            try FileManager.default.createDirectory(
                at: folder, withIntermediateDirectories: false,
                attributes: [.posixPermissions: 0o700])
            let path = { (name: String) in folder.appendingPathComponent(name).path }
            try writePrivately(used, to: folder.appendingPathComponent("choices.json"))
            _ = try await engine.call(
                workspace: run,
                arguments: [
                    "cloud-pack", "--choices", path("choices.json"), "--out", path("pack.md"),
                    "--send", path("send.txt"), "--statements", path("statements.txt"),
                    "--legend", path("legend.json"), "--buildings", path("buildings.json"),
                    "--research", path("research.json"),
                ])
            let text = try String(contentsOfFile: path("send.txt"), encoding: .utf8)
            let legend = try decode(CloudLegend.self, folder.appendingPathComponent("legend.json"))
            guard run == self.run else { return }
            preview = Preview(
                text: text,
                buildings: CloudBuildings.read(folder.appendingPathComponent("buildings.json")),
                research: CloudResearch.read(folder.appendingPathComponent("research.json")),
                file: used, legend: legend)
            notice = nil
        } catch is CancellationError {
            // Setup was closed during the reading: nothing to tell.
            preview = nil
        } catch {
            preview = nil
            notice = "The text to send could not be made: \(Self.message(error))"
        }
    }

    /// The run's lock, taken without waiting; nil, saying why, while another copy of the
    /// app holds it.
    private func lockRun(_ run: URL) -> RunLock? {
        do {
            return try RunLock(run: run)
        } catch {
            notice = error.localizedDescription
            return nil
        }
    }

    // MARK: Sending

    /// Sends exactly the text made for the preview; once the dossier is back, the quiz is
    /// written without another click (`quizWanted`). The preview's files become the run's
    /// record of what was sent, so never while a dossier exists or its job runs or is done.
    func createDossier() {
        guard let run, offered, let preview, previewCurrent, hasKey, task == nil,
            dossier == nil
        else { return }
        switch jobs.current(run: run, kind: .dossier)?.state {
        case .running?, .done?: return
        case nil, .starting?, .failed?, .refused?, .cancelled?: break
        }
        guard let lock = lockRun(run) else { return }
        defer { withExtendedLifetime(lock) {} }
        do {
            let folder = try cloudFolder(run)
            let sent = folder.appendingPathComponent("sent", isDirectory: true)
            let shown = folder.appendingPathComponent("preview/send.txt")
            guard try Data(contentsOf: shown) == Data(preview.text.utf8) else {
                notice = "The text to send changed after it was made, so nothing was sent."
                self.preview = nil
                return
            }
            try? FileManager.default.removeItem(at: sent)
            try FileManager.default.moveItem(
                at: folder.appendingPathComponent("preview", isDirectory: true), to: sent)
            try writePrivately(Data(), to: quizWanted)
            legend = preview.legend
            self.preview = nil
        } catch {
            notice = "The text to send could not be kept: \(Self.message(error))"
            return
        }
        forgetRefused(.dossier)
        start(.dossier, mayPayAgain: false)
    }

    /// The owner's Write the quiz, for a dossier whose quiz failed, was stopped, or was never
    /// asked for.
    func writeStatements() {
        guard dossier != nil, quiz == nil, task == nil else { return }
        forgetRefused(.statements)
        start(.statements, mayPayAgain: false)
    }

    /// The owner's Stop, offered for the quiz: Google cancels and deletes the job.
    func stop() {
        guard stoppable else { return }
        task?.cancel()
    }

    /// The app is quitting: the job keeps running at Google, and the next launch picks it
    /// up. Nothing is cancelled and nothing is charged again.
    func detach() async {
        leaving.raise()
        await task?.value
    }

    /// The owner's answer to the question shown, which may since have been cleared.
    func answerPayAgain(_ question: PayAgain, _ yes: Bool) {
        if payAgain?.id == question.id { payAgain = nil }
        if yes && question.run == run { start(question.kind, mayPayAgain: true) }
    }

    /// Refused requests cost nothing, so trying again needs no question.
    private func forgetRefused(_ kind: CloudJob.Kind) {
        guard let run, let job = jobs.current(run: run, kind: kind), job.state == .refused
        else { return }
        try? jobs.update(job.ref) { $0.replaced = true }
    }

    /// `resume` picks up a job already running at Google; no new request can be sent. Without
    /// the key, it waits for it (`pending`).
    private func start(
        _ kind: CloudJob.Kind, mayPayAgain: Bool, resume: Bool = false, body ready: Data? = nil
    ) {
        // Nothing new is sent while the app quits.
        guard let run, task == nil, !leaving.value else { return }
        guard let key else {
            pending = Pending(
                run: run, kind: kind, mayPayAgain: mayPayAgain, resume: resume, body: ready)
            return
        }
        let body: Data
        do {
            body = try ready ?? (resume ? Data() : self.body(kind))
        } catch {
            notice = "The request could not be made: \(Self.message(error))"
            return
        }
        // A new dossier request may first have Google Maps name the buildings, in the same
        // conversation; whether is decided once the run's lock is held.
        let fresh = kind == .dossier && !resume && ready == nil
        let buildingsFile = sentFile("buildings.json")
        let researchFile = sentFile("research.json")
        notice = nil
        blocked = false
        activity = .sending(kind)
        let runner = runner()
        taskRun = run
        taskKind = kind
        atGoogle = true
        let (updates, sink) = AsyncStream.makeStream(of: CloudJobRunner.Progress.self)
        Task { [weak self] in
            for await progress in updates {
                guard let self, self.run == run, self.atGoogle else { continue }
                self.activity = .waiting(
                    kind, minutes: progress.minutes, connected: progress.connected)
            }
        }
        let jobs = jobs
        task = Task { [weak self, runner] in
            let result: Result<CloudJobRunner.Outcome, Error>
            do {
                // Held from the first building to the dossier's end, so another copy of the
                // app never joins halfway; let go before the next job can start.
                let lock = try RunLock(run: run)
                defer { withExtendedLifetime(lock) {} }
                var body = body
                // Asked only now: another copy of the app may have moved on meanwhile.
                let history =
                    fresh && Self.needsBuildings(run: run, jobs: jobs, mayPayAgain: mayPayAgain)
                let buildings = history ? CloudBuildings.read(buildingsFile) : []
                let research = history ? CloudResearch.read(researchFile) : []
                var answers: [CloudBuildings.Answer] = []
                if !buildings.isEmpty {
                    answers += try await Self.nameBuildings(
                        buildings, runner: runner, jobs: jobs, run: run, key: key
                    ) { done in
                        Task { @MainActor in
                            guard let self, self.run == run, self.atGoogle else { return }
                            self.activity = .naming(done: done, of: buildings.count)
                        }
                    }
                }
                if !research.isEmpty {
                    answers += try await Self.researchPeople(
                        research, runner: runner, jobs: jobs, run: run, key: key,
                        mayPayAgain: mayPayAgain
                    ) { done in
                        Task { @MainActor in
                            guard let self, self.run == run, self.atGoogle else { return }
                            self.activity = .researching(done: done, of: research.count)
                        }
                    }
                }
                if !answers.isEmpty {
                    body = try Self.withHistory(body, answers)
                    if self?.run == run { self?.activity = .sending(kind) }
                }
                result = .success(
                    try await runner.run(
                        kind, body: body, run: run, key: key, mayPayAgain: mayPayAgain
                    ) { sink.yield($0) })
            } catch {
                result = .failure(error)
            }
            sink.finish()
            // Ended at Google: only its result is saved now, which Stop must not cut short.
            self?.atGoogle = false
            switch result {
            case .success(let outcome): await self?.finished(kind, outcome, run: run, key: key)
            case .failure(let error): await self?.failed(kind, error, run: run, key: key)
            }
        }
    }

    /// A runner for this model's jobs; it stops watching once the app quits.
    private func runner() -> CloudJobRunner {
        var runner = CloudJobRunner(client: gemini, list: jobs)
        runner.clock = clock
        runner.pollSeconds = pollSeconds
        let leaving = leaving
        runner.leaving = { leaving.value }
        return runner
    }

    private func finished(
        _ kind: CloudJob.Kind, _ outcome: CloudJobRunner.Outcome, run: URL, key: String
    ) async {
        // Still holding the task slot meanwhile, so no new dossier starts before this one is
        // let go.
        if kind == .dossier { await releaseBuildings(run, key: key) }
        ended(run, key: key)
        guard run == self.run else { return }
        switch kind {
        case .dossier:
            checkDossier(outcome.interaction)
            resume()
        case .statements, .replacements: settleStatements()
        case .building, .research: break
        }
    }

    /// Whether a new dossier request first has Google Maps name the buildings: not when one
    /// is already running or saved, nor after a try that may have been paid for unless the
    /// owner said to try again. Asked holding the run's lock.
    nonisolated static func needsBuildings(run: URL, jobs: CloudJobList, mayPayAgain: Bool)
        -> Bool
    {
        switch jobs.current(run: run, kind: .dossier)?.state {
        case .running?, .done?: return false
        case .starting?, .failed?, .cancelled?: return mayPayAgain
        default: return true
        }
    }

    /// The dossier has ended: Google's copies of building answers that an earlier version of
    /// the app kept at Google for the dossier to continue are deleted, with the key they were
    /// sent with. Answers asked now are deleted as soon as they are saved.
    private func releaseBuildings(_ run: URL, key: String) async {
        let runner = runner()
        // Outside the task Stop cancelled, or no delete would be sent.
        await Task.detached { await runner.release(run: run, key: key) }.value
    }

    /// The task slot is free again. Unless the app quits, Google's copies are deleted with
    /// the key the job was sent with, and a job the run on screen left waiting meanwhile is
    /// picked up.
    private func ended(_ run: URL, key: String) {
        task = nil
        taskRun = nil
        taskKind = nil
        atGoogle = false
        if run == self.run { activity = nil }
        guard !leaving.value else { return }
        cleanUpLater(key: key)
        if run != self.run { resume() }
    }

    private func failed(_ kind: CloudJob.Kind, _ error: Error, run: URL, key: String) async {
        let problem = error as? CloudJobProblem
        // Quitting leaves kept answers for the next launch; another copy of the app, or
        // another key, owns them and their copies at Google.
        if kind == .dossier && ![.leftRunning, .otherCopy, .otherKey].contains(problem) {
            await releaseBuildings(run, key: key)
        }
        ended(run, key: key)
        guard problem != .leftRunning, run == self.run else { return }
        if kind == .replacements {
            // Asked once only: the quiz goes ahead with the statements that passed.
            notice =
                "The replacement statements did not come back, so the quiz has fewer than "
                + "\(CloudChecks.wanted)."
            settleStatements(mayAsk: false)
            return
        }
        switch error {
        case CloudJobProblem.mayHaveBeenCharged, CloudJobProblem.lastTryEnded:
            var message = error.localizedDescription
            if kind == .dossier {
                message +=
                    " Sending again also sends any research request that failed, about $0.25 each."
            }
            payAgain = PayAgain(run: run, kind: kind, message: message)
        case GeminiProblem.blocked where kind == .dossier:
            blocked = true
            notice =
                "Google sent back no text, which is how its safety filter stops a request. "
                + "Trying again costs again."
        case GeminiProblem.blocked:
            notice = "Google sent back no statements. Trying again costs again."
        case GeminiProblem.wrongKey:
            notice = error.localizedDescription
        case is CancellationError:
            notice = CloudJobProblem.stopped.errorDescription
        default:
            notice = Self.message(error)
        }
    }

    // MARK: Request bodies

    private func body(_ kind: CloudJob.Kind) throws -> Data {
        switch kind {
        case .building:
            // Made in `nameBuildings`, one per home or workplace.
            throw CocoaError(.featureUnsupported)
        case .research:
            // Made in `researchPeople`, one per person.
            throw CocoaError(.featureUnsupported)
        case .dossier:
            return try Self.dossierBody(String(contentsOf: sentFile("send.txt"), encoding: .utf8))
        case .statements:
            return try Self.statementsBody(Self.firstStatementsInput(statementsInput()))
        case .replacements:
            // Made in `settleStatements`, from the statements already checked.
            throw CocoaError(.featureUnsupported)
        }
    }

    /// One home's or workplace's building, from Google Maps around its position: a request
    /// of its own, so it is billed for nothing but itself.
    nonisolated static func buildingBody(_ request: CloudBuildings.Request) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": request.input,
            "tools": [
                [
                    "type": "google_maps", "latitude": request.latitude,
                    "longitude": request.longitude,
                ]
            ],
            "generation_config": ["thinking_level": "low"],
        ])
    }

    /// The same request, after Google Maps' answers as earlier turns of its conversation:
    /// each question and its answer, then the request's own text, unchanged. They reach the
    /// dossier as conversation history, never written into the pack. Sent this way, not by
    /// continuing a chain of stored requests, each answer is billed once more, as part of
    /// the dossier, instead of again with every later request.
    nonisolated static func withHistory(_ body: Data, _ answers: [CloudBuildings.Answer])
        throws -> Data
    {
        guard !answers.isEmpty,
            var object = try JSONSerialization.jsonObject(with: body) as? [String: Any],
            let text = object["input"] as? String
        else { return body }
        let turn = { (type: String, text: String) -> [String: Any] in
            ["type": type, "content": [["type": "text", "text": text]]]
        }
        object["input"] =
            answers.flatMap { [turn("user_input", $0.asked), turn("model_output", $0.answered)] }
            + [turn("user_input", text)]
        return try JSONSerialization.data(withJSONObject: object)
    }

    /// Asks Google Maps for each building, one request at a time, and returns the answers
    /// for the dossier's conversation history. Each request is deleted at Google once its
    /// answer is saved. A place that fails is left out; quitting ends it all. A saved
    /// answer is reused, until Create again or Delete; a request still running with another
    /// key is asked again without asking the owner, as these requests are cheap. The caller
    /// holds the run's lock.
    nonisolated static func nameBuildings(
        _ requests: [CloudBuildings.Request], runner: CloudJobRunner, jobs: CloudJobList,
        run: URL, key: String, progress: @escaping @Sendable (Int) -> Void
    ) async throws -> [CloudBuildings.Answer] {
        var answers: [CloudBuildings.Answer] = []
        for (index, request) in requests.enumerated() {
            try Task.checkCancellation()
            progress(index)
            if let earlier = jobs.current(run: run, kind: .building, spot: request.spot),
                earlier.state == .running, !earlier.sentWith(key)
            {
                try jobs.update(earlier.ref) { $0.markReplaced() }
            }
            do {
                let outcome = try await runner.run(
                    .building, spot: request.spot, body: try buildingBody(request), run: run,
                    key: key, mayPayAgain: true)
                let answered = outcome.interaction.text.trimmingCharacters(
                    in: .whitespacesAndNewlines)
                if !answered.isEmpty {
                    answers.append(.init(asked: request.input, answered: answered))
                }
            } catch let problem as CloudJobProblem
                where [.stopped, .leftRunning, .otherCopy, .unreadableList].contains(problem)
            {
                throw problem
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                // A cancelled task still ends it all.
                try Task.checkCancellation()
                continue
            }
        }
        progress(requests.count)
        return answers
    }

    /// Web research about the owner or one person they named: a request of its own, with search,
    /// so it is billed for nothing but itself.
    nonisolated static func researchBody(_ request: CloudResearch.Request) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": request.input,
            "tools": [["type": "google_search"], ["type": "url_context"]],
            "generation_config": ["thinking_level": "low"],
        ])
    }

    /// How many research requests run at once.
    nonisolated static let researchWidth = 4

    /// Researches the owner, then each person, `researchWidth` at a time, and returns the
    /// answers in the engine's order for the dossier's conversation history. The owner's
    /// answer, when a page fits, starts everyone else's conversation: the schools and
    /// employers it names find people whose pages write their name differently. Someone a
    /// page was found about is looked at a second time, for the rest of their story; anyone
    /// else is not. Each request is deleted at Google once its answer is saved. A person whose request fails is left out; quitting
    /// ends it all, and every request already sent ends first, each as quitting leaves it:
    /// one ending never cancels the others. A saved answer is reused,
    /// until Create again or Delete. A request that failed, or may have been paid for, is
    /// sent again only with the owner's yes to try the dossier again (`mayPayAgain`), as
    /// each costs about $0.25; else that person is left out. The caller holds the run's lock.
    nonisolated static func researchPeople(
        _ requests: [CloudResearch.Request], runner: CloudJobRunner, jobs: CloudJobList,
        run: URL, key: String, mayPayAgain: Bool, progress: @escaping @Sendable (Int) -> Void
    ) async throws -> [CloudBuildings.Answer] {
        progress(0)
        var answers = [CloudBuildings.Answer?](repeating: nil, count: requests.count)
        var ownersAnswer: CloudBuildings.Answer?
        var first = 0
        if let owner = requests.first, owner.owner == true {
            answers[0] = try await researchOne(
                owner, after: nil, runner: runner, jobs: jobs, run: run, key: key,
                mayPayAgain: mayPayAgain)
            ownersAnswer = answers[0].flatMap {
                CloudResearch.nothingFits($0.answered) ? nil : $0
            }
            first = 1
            progress(first)
        }
        let background = ownersAnswer
        var ended: (any Error)?
        await withTaskGroup(of: (Int, Result<CloudBuildings.Answer?, any Error>).self) { group in
            var next = first
            var done = first
            func add() {
                guard ended == nil, next < requests.count else { return }
                let (index, request) = (next, requests[next])
                next += 1
                group.addTask {
                    do {
                        return (
                            index,
                            .success(
                                try await researchOne(
                                    request, after: background, runner: runner, jobs: jobs,
                                    run: run, key: key, mayPayAgain: mayPayAgain))
                        )
                    } catch {
                        return (index, .failure(error))
                    }
                }
            }
            for _ in 0..<researchWidth { add() }
            while let (index, result) = await group.next() {
                switch result {
                case .success(let answer): answers[index] = answer
                case .failure(let error): ended = ended ?? error
                }
                done += 1
                progress(done)
                add()
            }
        }
        if let ended { throw ended }
        return answers.compactMap { $0 }
    }

    /// One person's research: nil when the request fails, thrown when it all must end. The
    /// dossier gets the last answer, which repeats what the first look found; if the second
    /// look fails, the first look's answer stands. `background` is the owner's own question
    /// and answer; someone already asked about without it keeps that answer, so an owner's
    /// request that works only on a later try never has everyone paid for again.
    private nonisolated static func researchOne(
        _ request: CloudResearch.Request, after background: CloudBuildings.Answer?,
        runner: CloudJobRunner, jobs: CloudJobList,
        run: URL, key: String, mayPayAgain: Bool
    ) async throws -> CloudBuildings.Answer? {
        let ask = { (spot: String, body: Data) in
            try await researchAnswer(
                spot, body, runner: runner, jobs: jobs, run: run, key: key,
                mayPayAgain: mayPayAgain)
        }
        let alone = try researchBody(request)
        var before = background.map { [$0] } ?? []
        if let earlier = jobs.current(run: run, kind: .research, spot: request.id),
            [.done, .running].contains(earlier.state),
            earlier.asked == CloudJob.requestHash(alone)
        {
            before = []
        }
        guard var answered = try await ask(request.id, try withHistory(alone, before)) else {
            return nil
        }
        if let more = request.more, !CloudResearch.nothingFits(answered) {
            var second = request
            second.input = more
            let body = try withHistory(
                researchBody(second), before + [.init(asked: request.input, answered: answered)])
            answered = try await ask(request.moreID, body) ?? answered
        }
        return .init(asked: request.input, answered: CloudResearch.told(answered, about: request))
    }

    /// One research request's answer: nil when it fails or is empty, thrown when it all must
    /// end.
    private nonisolated static func researchAnswer(
        _ spot: String, _ body: Data, runner: CloudJobRunner, jobs: CloudJobList,
        run: URL, key: String, mayPayAgain: Bool
    ) async throws -> String? {
        try Task.checkCancellation()
        if let earlier = jobs.current(run: run, kind: .research, spot: spot),
            earlier.state == .running, !earlier.sentWith(key)
        {
            try jobs.update(earlier.ref) { $0.markReplaced() }
        }
        do {
            let outcome = try await runner.run(
                .research, spot: spot, body: body, run: run, key: key,
                mayPayAgain: mayPayAgain)
            let answered = outcome.interaction.text.trimmingCharacters(
                in: .whitespacesAndNewlines)
            return answered.isEmpty ? nil : answered
        } catch let problem as CloudJobProblem
            where [.stopped, .leftRunning, .otherCopy, .unreadableList].contains(problem)
        {
            throw problem
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            // A cancelled task still ends it all.
            try Task.checkCancellation()
            return nil
        }
    }

    nonisolated static func dossierBody(_ text: String) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": text,
            "tools": [["type": "google_search"], ["type": "url_context"]],
            "generation_config": ["thinking_level": "high"],
        ])
    }

    nonisolated static let topics = [
        "phase", "relationship", "date", "home", "travel", "work_study", "money", "identity",
        "habit", "preference", "character", "sensitive",
    ]

    /// No search: the research is done, and statements need no search links beside them.
    nonisolated static func statementsBody(_ text: String) throws -> Data {
        let item: [String: Any] = [
            "type": "object", "required": ["text", "topic", "type", "confidence", "people", "why"],
            "properties": [
                "text": ["type": "string"], "topic": ["type": "string", "enum": topics],
                "type": ["type": "string", "enum": ["direct", "inferred", "surprising"]],
                "confidence": ["type": "string", "enum": ["high", "medium", "low"]],
                "people": ["type": "array", "items": ["type": "string"]],
                "why": ["type": "string"],
            ],
        ]
        return try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": text,
            "generation_config": ["thinking_level": "medium", "max_output_tokens": 60000],
            "response_format": [
                "type": "text", "mime_type": "application/json",
                "schema": [
                    "type": "object", "required": ["statements"],
                    "properties": ["statements": ["type": "array", "items": item]],
                ],
            ],
        ])
    }

    /// The statement instructions, the pack as sent, and the dossier as it came back.
    private func statementsInput() throws -> String {
        let prompt = try String(contentsOf: sentFile("statements.txt"), encoding: .utf8)
        let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
        guard let dossier else { throw CocoaError(.fileReadNoSuchFile) }
        return prompt + "\nEVIDENCE\n" + pack + "\n\nFILE\n" + dossier.text
    }

    /// The task again after the evidence and the file. With it only at the top, 100,000 tokens
    /// earlier, Gemini once answered with no statements at all (step 7).
    nonisolated static func firstStatementsInput(_ base: String) -> String {
        base + "\n\nEND OF FILE\nNow write all \(CloudChecks.asked) statements, following every "
            + "rule above."
    }

    /// How many to ask for when some are missing: a few spare, since some fail the checks
    /// again; only the first that pass are used.
    nonisolated static func toAskFor(missing: Int) -> Int {
        missing + max(4, missing / 10)
    }

    nonisolated static func replacementsInput(_ base: String, kept: [CloudChecks.Statement])
        -> String
    {
        let written = kept.enumerated().map { "\($0.offset + 1). \($0.element.text)" }
        let more = toAskFor(missing: CloudChecks.wanted - kept.count)
        // Asked only for "more" after 97 written, Gemini once answered with none (step 7).
        return base + "\n\nEND OF FILE\n\nALREADY WRITTEN AND CHECKED\n"
            + (written.isEmpty ? "(none)" : written.joined(separator: "\n"))
            + "\n\nYOUR ANSWER NOW\nThe statements above are kept; they are not part of your "
            + "answer. Write exactly \(more) new statements about the owner, each about a fact "
            + "none of the statements above covers, following every rule above. Return only "
            + "the \(more) new statements."
    }

    // MARK: Dossier

    private func loadDossier() {
        guard let run, let reply = CloudJobRunner.usableReply(replyFile(.dossier)) else { return }
        let notes = try? JSONDecoder().decode(
            CloudDossier.Notes.self, from: Data(contentsOf: file("dossier.notes.json")))
        if let notes {
            dossier = Self.dossier(
                reply, notes: notes, cost: dossierCost(run), buildings: buildingAnswers(),
                research: researchReplies())
        } else {
            checkDossier(reply)
        }
    }

    /// The check on the returned text, for the run on screen: labels written that were
    /// never sent, or written another way. Its notes are kept beside the reply.
    private func checkDossier(_ reply: GeminiInteraction) {
        guard let run else { return }
        do {
            let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
            let labels = CloudChecks.labelProblems(reply: reply.text, pack: pack)
            let notes = CloudDossier.Notes(invented: labels.invented, altered: labels.altered)
            try writePrivately(try JSONEncoder().encode(notes), to: file("dossier.notes.json"))
            dossier = Self.dossier(
                reply, notes: notes, cost: dossierCost(run), buildings: buildingAnswers(),
                research: researchReplies())
        } catch {
            notice = "The dossier came back, but could not be checked: \(Self.message(error))"
        }
    }

    /// The research replies' searches count with the dossier's own, and their search links
    /// are shown with its, as Google requires.
    private static func dossier(
        _ reply: GeminiInteraction, notes: CloudDossier.Notes, cost: Double?,
        buildings: [CloudDossier.Building], research: [GeminiInteraction]
    )
        -> CloudDossier
    {
        var seen = Set<String>()
        let searchLinks = ([reply] + research).flatMap { suggestions($0.raw) }.filter {
            seen.insert($0).inserted
        }
        return CloudDossier(
            text: reply.text, labels: CloudChecks.labels(in: reply.text),
            sources: reply.sources.filter { safeLink($0.url) != nil },
            buildings: buildings, suggestions: searchLinks,
            searches: ([reply] + research).map(\.searches.count).reduce(0, +), cost: cost,
            notes: notes)
    }

    /// The saved answers about each person researched, both looks.
    private func researchReplies() -> [GeminiInteraction] {
        CloudResearch.read(sentFile("research.json")).flatMap { [$0.id, $0.moreID] }.compactMap {
            CloudJobRunner.usableReply(file(CloudJobRunner.replyName(.research, $0)))
        }
    }

    /// Google Maps' answer for each home and workplace asked about, with its sources.
    private func buildingAnswers() -> [CloudDossier.Building] {
        CloudBuildings.read(sentFile("buildings.json")).compactMap { request in
            guard
                let reply = CloudJobRunner.usableReply(
                    file(CloudJobRunner.replyName(.building, request.spot)))
            else { return nil }
            return CloudDossier.Building(
                spot: request.spot,
                text: reply.text.trimmingCharacters(in: .whitespacesAndNewlines),
                sources: reply.places.filter { Self.safeLink($0.url) != nil })
        }
    }

    /// The dossier with the Google Maps and research requests it continued.
    private func dossierCost(_ run: URL) -> Double? {
        guard let cost = jobs.current(run: run, kind: .dossier)?.cost else { return nil }
        let buildings = CloudBuildings.read(sentFile("buildings.json")).reduce(cost) {
            $0 + (jobs.current(run: run, kind: .building, spot: $1.spot)?.cost ?? 0)
        }
        return CloudResearch.read(sentFile("research.json")).flatMap { [$0.id, $0.moreID] }
            .reduce(buildings) {
                $0 + (jobs.current(run: run, kind: .research, spot: $1)?.cost ?? 0)
            }
    }

    /// Google's search links: `search_suggestions` in each search result.
    nonisolated static func suggestions(_ raw: Data) -> [String] {
        guard let object = try? JSONSerialization.jsonObject(with: raw) as? [String: Any],
            let steps = object["steps"] as? [[String: Any]]
        else { return [] }
        var seen = Set<String>()
        return steps.filter { $0["type"] as? String == "google_search_result" }
            .flatMap { $0["result"] as? [[String: Any]] ?? [] }
            .compactMap { $0["search_suggestions"] as? String }
            .filter { seen.insert($0).inserted }
    }

    /// Only http and https links open, and only in the owner's browser.
    nonisolated static func safeLink(_ text: String) -> URL? {
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased(),
            ["http", "https"].contains(scheme), url.host?.isEmpty == false
        else { return nil }
        return url
    }

    // MARK: Statements

    /// Drops what breaks the rules; asks once for replacements (unless `mayAsk` is false,
    /// as after they failed); then the quiz, scored out of what is left. A reply that can't
    /// be read counts as no statements. With none left at all, no quiz is kept: both
    /// replies give way, so Write the quiz asks Gemini afresh. For the run on screen,
    /// at once: nothing is awaited, so the owner can't open another run halfway.
    private func settleStatements(mayAsk: Bool = true) {
        guard let run, quiz == nil else { return }
        do {
            let asked = jobs.current(run: run, kind: .replacements)
            var kept = try checkedStatements(replacements: asked?.state == .done)
            if kept.count < CloudChecks.wanted && asked == nil && mayAsk {
                let body = try Self.statementsBody(
                    Self.replacementsInput(statementsInput(), kept: kept))
                start(.replacements, mayPayAgain: false, body: body)
                return
            }
            guard !kept.isEmpty else {
                for kind in [CloudJob.Kind.statements, .replacements] {
                    if let job = jobs.current(run: run, kind: kind) {
                        try? jobs.update(job.ref) { $0.markReplaced() }
                    }
                    try? FileManager.default.removeItem(at: replyFile(kind))
                }
                notice =
                    "Gemini wrote no statements that could be used. Write the quiz asks again, "
                    + "for about \(Self.quizPrice)."
                return
            }
            kept = Array(kept.prefix(CloudChecks.wanted))
            let quiz = CloudQuiz(statements: kept, dropped: CloudChecks.wanted - kept.count)
            try saveQuiz(quiz)
            self.quiz = quiz
        } catch {
            notice = "The statements could not be read: \(Self.message(error))"
        }
    }

    /// The statements that pass every check, with the replacements when asked for. A reply
    /// that can't be read, or isn't the statements list, adds none.
    private func checkedStatements(replacements: Bool) throws -> [CloudChecks.Statement] {
        let read = { (kind: CloudJob.Kind) -> [CloudChecks.Statement] in
            guard let data = try? Data(contentsOf: self.replyFile(kind)),
                let reply = try? GeminiInteraction(json: data),
                let rows = try? Self.statements(reply.text)
            else { return [] }
            return rows
        }
        var kept = try passing(Array(read(.statements).prefix(CloudChecks.asked)))
        if replacements {
            kept = try passing(kept + read(.replacements))
        }
        return kept
    }

    /// The statements that break no rule, in order.
    private func passing(_ rows: [CloudChecks.Statement]) throws -> [CloudChecks.Statement] {
        let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
        let legend = try decode(CloudLegend.self, sentFile("legend.json"))
        let drop = CloudChecks.statementsToDrop(rows, pack: pack, ownerNames: legend.ownerNames)
        return rows.indices.filter { drop[$0] == nil }.map { rows[$0] }
    }

    /// The statements in Google's reply. Missing fields are left empty, not fatal.
    nonisolated static func statements(_ text: String) throws -> [CloudChecks.Statement] {
        guard
            let object = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any],
            let rows = object["statements"] as? [[String: Any]]
        else { throw GeminiProblem.unreadable }
        return rows.compactMap { row in
            guard let text = (row["text"] as? String)?.trimmingCharacters(in: .whitespaces),
                !text.isEmpty
            else { return nil }
            return CloudChecks.Statement(
                text: text, topic: row["topic"] as? String ?? "",
                type: row["type"] as? String ?? "", confidence: row["confidence"] as? String ?? "",
                people: row["people"] as? [String] ?? [], why: row["why"] as? String ?? "")
        }
    }

    func answer(_ index: Int, _ answer: CloudQuiz.Answer) {
        guard var quiz, quiz.answers.indices.contains(index) else { return }
        quiz.answers[index] = answer
        do {
            try saveQuiz(quiz)
            self.quiz = quiz
        } catch {
            notice = "The answer could not be saved: \(Self.message(error))"
        }
    }

    private func saveQuiz(_ quiz: CloudQuiz) throws {
        try writePrivately(try JSONEncoder().encode(quiz), to: file("quiz.json"))
    }

    // MARK: Again and delete

    /// Deletes the dossier and the quiz from this Mac now, answers included, so setup can
    /// send again; what was sent stays. Google's copies are deleted, and a delete that failed
    /// is tried again while the app has the key. False, deleting nothing, while this run is busy or another copy
    /// of the app works on it.
    @discardableResult func createAgain() -> Bool {
        guard let run, let lock = startOver(run) else { return false }
        withExtendedLifetime(lock) {}
        return true
    }

    /// Everything Create again deletes, and the rest of the run's cloud folder with it: the
    /// text that was sent, the last reading, and files earlier versions kept. Only the job
    /// list stays, so Google's copies are still deleted. False, deleting nothing, while this
    /// run is busy or another copy of the app works on it.
    @discardableResult func deleteDossier() -> Bool {
        guard let run, let lock = startOver(run) else { return false }
        defer { withExtendedLifetime(lock) {} }
        let folder = file("")
        for name in (try? FileManager.default.contentsOfDirectory(atPath: folder.path)) ?? []
        where name != RunLock.file {
            try? FileManager.default.removeItem(at: folder.appendingPathComponent(name))
        }
        legend = nil
        preview = nil
        return true
    }

    /// What Create again and Delete share. Returns the run's lock, still held, or nil when
    /// they must not go ahead.
    private func startOver(_ run: URL) -> RunLock? {
        guard !running, activity == nil, let lock = lockRun(run) else { return nil }
        try? jobs.change { list in
            for i in list.indices where list[i].run == run.path { list[i].markReplaced() }
        }
        let replies = [CloudJob.Kind.dossier, .statements, .replacements].map {
            CloudJobRunner.replyName($0)
        }
        let saved = (try? FileManager.default.contentsOfDirectory(atPath: file("").path)) ?? []
        let buildings = saved.filter { name in
            [CloudJob.Kind.building, .research].contains {
                name.hasPrefix($0.rawValue + "-")
            } && name.hasSuffix(".reply.json")
        }
        for name in replies + buildings + ["dossier.notes.json", "quiz.json"] {
            try? FileManager.default.removeItem(at: file(name))
        }
        dossier = nil
        quiz = nil
        blocked = false
        notice = nil
        payAgain = nil
        pending = nil
        cleanUpLater()
        return lock
    }

    /// Deletes in the background what Google still stores for any run: with the key a job
    /// was just sent with, or else the one entered.
    private func cleanUpLater(key: String? = nil) {
        guard let key = key ?? self.key else { return }
        let runner = runner()
        Task.detached { _ = await runner.cleanUp(key: key) }
    }

    // MARK: Files

    /// A file in the cloud folder of the run on screen.
    private func file(_ name: String) -> URL {
        (run ?? URL(fileURLWithPath: "/nonexistent")).appendingPathComponent("cloud/\(name)")
    }
    private func sentFile(_ name: String) -> URL { file("sent/\(name)") }
    /// Left by the click that creates the dossier, which paid for its quiz too. A dossier from
    /// before there was one click for both has none, so opening it never sends a quiz unasked.
    private var quizWanted: URL { sentFile("quiz.wanted") }
    private func replyFile(_ kind: CloudJob.Kind) -> URL {
        file(CloudJobRunner.replyName(kind))
    }

    private func decode<T: Decodable>(_ type: T.Type, _ file: URL) throws -> T {
        try snake().decode(type, from: Data(contentsOf: file))
    }
    private func snake() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }

    nonisolated static func message(_ error: Error) -> String {
        let text = error.localizedDescription
        for line in text.split(separator: "\n").reversed() {
            if let body = try? JSONSerialization.jsonObject(with: Data(line.utf8))
                as? [String: Any], let message = body["error"] as? String
            {
                return message
            }
        }
        return text
    }
}
