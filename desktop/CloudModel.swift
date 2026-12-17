import Combine
import Foundation

// MARK: What the engine gives the app. These stay on this Mac.

/// A place in the pack, from its private legend.
struct CloudPlace: Decodable, Identifiable, Equatable, Sendable {
    var id: String
    var kind: String
    /// Sent with its building and street; false for one sent as its area only, as a school
    /// where a possible child appears is.
    var exact: Bool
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
    /// The owner, and each person sent as a label: a possible child, or someone unnamed.
    struct Person: Decodable, Equatable, Sendable {
        var label: String
        var name: String?
        var owner: Bool
        var possibleChild: Bool
    }
    var values: [String: Value]
    var people: [Person]
    var unclear: String
    var spots: [CloudPlace]

    /// What the owner is called, so statements about them are not counted as about
    /// someone else.
    var ownerNames: [String] {
        people.filter(\.owner).flatMap { [$0.label, $0.name].compactMap { $0 } }
    }

    /// A label's meaning in a few words, or nil for one the pack never had.
    func explain(_ label: String) -> String? {
        if label == unclear { return "someone, unclear who" }
        if let person = people.first(where: { $0.label == label }) {
            return person.name ?? (person.possibleChild ? "a possible child" : "someone unnamed")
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
        if label == unclear { return "someone" }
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

    static func read(_ file: URL) -> [Request] {
        guard let data = try? Data(contentsOf: file) else { return [] }
        return (try? JSONDecoder().decode(CloudBuildings.self, from: data))?.spots ?? []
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
        /// Possible children's names Gemini wrote, by line.
        var hidden: [CloudChecks.HiddenName]
        /// Places called confirmed whose quoted clue isn't that place's own, by spot.
        var clues: [String: String]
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
        case sending(CloudJob.Kind)
        case waiting(CloudJob.Kind, minutes: Int, connected: Bool)

        /// What the finish card and the dossier window say while a job runs.
        var progressText: String {
            let writing = { (kind: CloudJob.Kind) in
                kind == .dossier
                    ? "Gemini is researching and writing your dossier" : "Writing your statements"
            }
            switch self {
            case .naming(let done, let of):
                return "Google Maps is naming the buildings at your homes and workplaces · "
                    + "\(done) of \(of)"
            case .waiting(let kind, let minutes, _): return "\(writing(kind)) · \(minutes) min"
            case .sending(let kind): return writing(kind)
            default: return writing(.dossier)
            }
        }

        /// The job a running activity is about; Google Maps' naming is part of the dossier's.
        var kind: CloudJob.Kind? {
            switch self {
            case .sending(let kind), .waiting(let kind, _, _): kind
            case .naming: .dossier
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
        /// The file the engine read to make it.
        var file: Data
        var legend: CloudLegend
    }

    @Published private(set) var run: URL?
    @Published private(set) var offered = false
    @Published private(set) var keySaved = false
    @Published private(set) var activity: Activity?
    @Published var notice: String?
    @Published var payAgain: PayAgain?
    @Published private(set) var preview: Preview?
    @Published private(set) var legend: CloudLegend?
    @Published private(set) var dossier: CloudDossier?
    @Published private(set) var quiz: CloudQuiz?
    /// The dossier came back with no text, which is how Google's filter blocks.
    @Published private(set) var blocked = false
    /// False once the job has ended at Google and only its result is saved: nothing is left
    /// for Stop to stop.
    @Published private(set) var stoppable = false
    /// The run whose job holds the one task slot, which all runs share.
    @Published private var taskRun: URL?

    let engine: any EngineCalling
    let keys: any KeyStore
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
        engine: any EngineCalling, keys: any KeyStore = KeychainStore(),
        gemini: GeminiClient = GeminiClient(), jobs: CloudJobList = CloudJobList()
    ) {
        self.engine = engine
        self.keys = keys
        self.gemini = gemini
        self.jobs = jobs
    }

    /// Current while the engine would be told exactly what it was told for the preview.
    var previewCurrent: Bool {
        guard let preview, let file = try? choicesFile() else { return false }
        return preview.file == file
    }
    var running: Bool { task != nil && taskRun == run }
    /// Another run's job holds the task slot: this run sends nothing until it ends.
    var busyElsewhere: Bool { task != nil && taskRun != run }
    /// What a running job shows; `activity` may be unset for a moment between updates.
    var progressText: String { (activity ?? .sending(.dossier)).progressText }

    /// What a dossier costs, with its Google Maps requests, and what the quiz costs.
    nonisolated static let dossierPrice = "$3–9"
    nonisolated static let quizPrice = "$1–1.50"

    var stage: Stage {
        guard offered, run != nil else { return .hidden }
        if running { return .running(activity?.kind ?? .dossier) }
        if let quiz {
            return quiz.complete
                ? .scored : .quiz(answered: quiz.answered, of: quiz.statements.count)
        }
        if dossier != nil { return .dossier }
        return keySaved ? .ready : .needsKey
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
            activity = running ? activity : nil
        }
        self.offered = offered && run != nil
        // The Keychain is read only for a run the dossier is offered for.
        guard self.offered else { return }
        refreshKey()
        // First, so nothing below keeps a failed delete from being tried again.
        cleanUpLater()
        legend = try? decode(CloudLegend.self, sentFile("legend.json"))
        loadDossier()
        quiz = try? JSONDecoder().decode(CloudQuiz.self, from: Data(contentsOf: file("quiz.json")))
        resume()
    }

    /// Picks up what this run left waiting: a chain of Google Maps requests or a job still
    /// running at Google, a request that may have started, or statements still to check.
    /// Called when the run is shown, and when another run's job frees the task slot.
    private func resume() {
        guard offered, let run, task == nil, !leaving.value else { return }
        // Quit while Google Maps was naming buildings: carry on, then send the dossier.
        let lastDossier = jobs.current(run: run, kind: .dossier)
        if lastDossier?.state != .running,
            let chain = jobs.all().first(where: {
                $0.run == run.path && $0.kind == .building && $0.keep == true && !$0.replaced
                    && ($0.state == .running || $0.state == .starting)
            })
        {
            // A chain begun after an earlier dossier try means the owner said to try again.
            start(.dossier, mayPayAgain: lastDossier.map { chain.started >= $0.started } ?? false)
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
        }
    }

    // MARK: Key

    func refreshKey() {
        keySaved = ((try? keys.load()) ?? nil) != nil
    }

    /// Checks the key with a tiny request holding no personal data, then saves it.
    @discardableResult func saveKey(_ typed: String) async -> Bool {
        activity = .checkingKey
        defer { activity = nil }
        do {
            let key = try KeyStoreProblem.check(typed)
            try await gemini.checkKey(key)
            try keys.save(key)
            keySaved = true
            notice = nil
            cleanUpLater()
            return true
        } catch {
            notice = error.localizedDescription
            return false
        }
    }

    /// Only the key a request was sent with can delete Google's copy, so the owner is told
    /// what is left that only the forgotten key can delete.
    func forgetKey() {
        let old = (try? keys.load()) ?? nil
        try? keys.delete()
        refreshKey()
        guard let old else { return }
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
                ])
            let text = try String(contentsOfFile: path("send.txt"), encoding: .utf8)
            let legend = try decode(CloudLegend.self, folder.appendingPathComponent("legend.json"))
            guard run == self.run else { return }
            preview = Preview(
                text: text,
                buildings: CloudBuildings.read(folder.appendingPathComponent("buildings.json")),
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

    /// Sends exactly the text made for the preview. The preview's files become the run's
    /// record of what was sent, so never while a dossier exists or its job runs or is done.
    func createDossier() {
        guard let run, offered, let preview, previewCurrent, keySaved, task == nil,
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
            legend = preview.legend
            self.preview = nil
        } catch {
            notice = "The text to send could not be kept: \(Self.message(error))"
            return
        }
        forgetRefused(.dossier)
        start(.dossier, mayPayAgain: false)
    }

    /// The owner's Continue to the quiz.
    func writeStatements() {
        guard dossier != nil, quiz == nil, task == nil else { return }
        forgetRefused(.statements)
        start(.statements, mayPayAgain: false)
    }

    /// The owner's Stop: Google cancels and deletes the job.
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

    /// `resume` picks up a job already running at Google; no new request can be sent.
    private func start(
        _ kind: CloudJob.Kind, mayPayAgain: Bool, resume: Bool = false, body ready: Data? = nil
    ) {
        // Nothing new is sent while the app quits.
        guard let run, task == nil, !leaving.value else { return }
        let key: String
        do {
            guard let saved = try keys.load() else {
                keySaved = false
                notice = "Add your Gemini key first."
                return
            }
            key = saved
        } catch {
            keySaved = false
            notice = error.localizedDescription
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
        notice = nil
        blocked = false
        activity = .sending(kind)
        let runner = runner()
        taskRun = run
        stoppable = true
        let (updates, sink) = AsyncStream.makeStream(of: CloudJobRunner.Progress.self)
        Task { [weak self] in
            for await progress in updates {
                guard let self, self.run == run, self.stoppable else { continue }
                self.activity = .waiting(
                    kind, minutes: progress.minutes, connected: progress.connected)
            }
        }
        let jobs = jobs
        task = Task { [weak self, runner] in
            let result: Result<CloudJobRunner.Outcome, Error>
            do {
                // Held from the first building to the dossier's end, so another copy of the
                // app never joins the chain halfway; let go before the next job can start.
                let lock = try RunLock(run: run)
                defer { withExtendedLifetime(lock) {} }
                var body = body
                // Asked only now: another copy of the app may have moved on meanwhile.
                let buildings =
                    fresh && Self.needsBuildings(run: run, jobs: jobs, mayPayAgain: mayPayAgain)
                    ? CloudBuildings.read(buildingsFile) : []
                if !buildings.isEmpty {
                    let previous = try await Self.nameBuildings(
                        buildings, runner: runner, jobs: jobs, run: run, key: key
                    ) { done in
                        Task { @MainActor in
                            guard let self, self.run == run, self.stoppable else { return }
                            self.activity = .naming(done: done, of: buildings.count)
                        }
                    }
                    body = try Self.withPrevious(body, previous)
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
            self?.stoppable = false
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
        // Still holding the task slot meanwhile, so no new chain starts before this one is
        // let go.
        if kind == .dossier { await releaseBuildings(run, key: key) }
        ended(run, key: key)
        guard run == self.run else { return }
        switch kind {
        case .dossier: checkDossier(outcome.interaction)
        case .statements, .replacements: settleStatements()
        case .building: break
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

    /// The dossier has ended: Google's copies of the building answers it continued are
    /// deleted, with the key the chain was sent with. Trying again asks Google Maps again.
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
        stoppable = false
        if run == self.run { activity = nil }
        guard !leaving.value else { return }
        cleanUpLater(key: key)
        if run != self.run { resume() }
    }

    private func failed(_ kind: CloudJob.Kind, _ error: Error, run: URL, key: String) async {
        let problem = error as? CloudJobProblem
        // Quitting leaves the chain for the next launch; another copy of the app, or
        // another key, owns the chain and its copies at Google.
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
            settleStatements()
            return
        }
        switch error {
        case CloudJobProblem.mayHaveBeenCharged, CloudJobProblem.lastTryEnded:
            payAgain = PayAgain(run: run, kind: kind, message: error.localizedDescription)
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
        case .dossier:
            return try Self.dossierBody(String(contentsOf: sentFile("send.txt"), encoding: .utf8))
        case .statements:
            return try Self.statementsBody(Self.firstStatementsInput(statementsInput()))
        case .replacements:
            // Made in `settleStatements`, from statements already cleared of children's names.
            throw CocoaError(.featureUnsupported)
        }
    }

    /// One home's or workplace's building, from Google Maps around its position. It
    /// continues `previous`, so the dossier can continue the whole conversation: Google
    /// Maps' answers reach it as conversation history, never written into the pack.
    nonisolated static func buildingBody(
        _ request: CloudBuildings.Request, previous: String?
    ) throws -> Data {
        var body: [String: Any] = [
            "model": GeminiClient.model, "input": request.input,
            "tools": [
                [
                    "type": "google_maps", "latitude": request.latitude,
                    "longitude": request.longitude,
                ]
            ],
            "generation_config": ["thinking_level": "low"],
        ]
        if let previous { body["previous_interaction_id"] = previous }
        return try JSONSerialization.data(withJSONObject: body)
    }

    /// The same request, continuing the conversation `previous`.
    nonisolated static func withPrevious(_ body: Data, _ previous: String?) throws -> Data {
        guard let previous,
            var object = try JSONSerialization.jsonObject(with: body) as? [String: Any]
        else { return body }
        object["previous_interaction_id"] = previous
        return try JSONSerialization.data(withJSONObject: object)
    }

    /// Asks Google Maps for each building, one request after another in one conversation,
    /// and returns the last job's number for the dossier to continue. Each one's copy stays
    /// at Google until the dossier ends. A place that fails is left out; Stop and quitting
    /// end it all. An answer is reused only while Google still has it in the same chain;
    /// otherwise, or when it was sent with another key, it is asked for again without
    /// asking the owner, as these requests are cheap. The caller holds the run's lock.
    nonisolated static func nameBuildings(
        _ requests: [CloudBuildings.Request], runner: CloudJobRunner, jobs: CloudJobList,
        run: URL, key: String, progress: @escaping @Sendable (Int) -> Void
    ) async throws -> String? {
        var previous: String?
        for (index, request) in requests.enumerated() {
            try Task.checkCancellation()
            progress(index)
            if let earlier = jobs.current(run: run, kind: .building, spot: request.spot) {
                let reusable =
                    earlier.previous == previous && earlier.keep == true
                    && !earlier.deletedAtGoogle && earlier.sentWith(key)
                    && (earlier.state == .done || earlier.state == .running)
                if !reusable { try jobs.update(earlier.ref) { $0.markReplaced() } }
            }
            do {
                let outcome = try await runner.run(
                    .building, spot: request.spot, keep: true,
                    body: try buildingBody(request, previous: previous), run: run, key: key,
                    mayPayAgain: true)
                previous = outcome.job.id ?? previous
            } catch let problem as CloudJobProblem
                where [.stopped, .leftRunning, .otherCopy, .unreadableList].contains(problem)
            {
                throw problem
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                // Stop while a request was failing still ends the chain.
                try Task.checkCancellation()
                continue
            }
        }
        progress(requests.count)
        return previous
    }

    nonisolated static func dossierBody(_ text: String) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": text,
            "tools": [["type": "google_search"], ["type": "url_context"]],
            "generation_config": ["thinking_level": "high"],
        ])
    }

    nonisolated static let topics = [
        "phase", "relationship", "date", "home", "travel", "work_study", "identity_money", "habit",
        "preference", "sensitive",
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

    /// The statement instructions, the pack as sent, and the dossier with possible
    /// children's names taken out.
    private func statementsInput() throws -> String {
        let prompt = try String(contentsOf: sentFile("statements.txt"), encoding: .utf8)
        let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
        guard let dossier else { throw CocoaError(.fileReadNoSuchFile) }
        let file = Self.withoutHiddenNames(dossier.text, dossier.notes.hidden)
        return prompt + "\nEVIDENCE\n" + pack + "\n\nFILE\n" + file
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

    /// Each possible child's name replaced by their label, line by line.
    nonisolated static func withoutHiddenNames(_ text: String, _ hits: [CloudChecks.HiddenName])
        -> String
    {
        var lines = text.components(separatedBy: "\n")
        for hit in hits where !hit.alsoNamed && hit.line >= 1 && hit.line <= lines.count {
            let word = NSRegularExpression.escapedPattern(for: hit.word)
            guard
                let pattern = try? NSRegularExpression(
                    pattern: "(?<![\\p{L}\\p{N}])" + word + "(?![\\p{L}\\p{N}])",
                    options: .caseInsensitive)
            else { continue }
            let line = lines[hit.line - 1]
            lines[hit.line - 1] = pattern.stringByReplacingMatches(
                in: line, range: NSRange(line.startIndex..., in: line),
                withTemplate: NSRegularExpression.escapedTemplate(for: hit.who))
        }
        return lines.joined(separator: "\n")
    }

    // MARK: Dossier

    private func loadDossier() {
        guard let run, let reply = CloudJobRunner.usableReply(replyFile(.dossier)) else { return }
        let notes = try? JSONDecoder().decode(
            CloudDossier.Notes.self, from: Data(contentsOf: file("dossier.notes.json")))
        if let notes {
            dossier = Self.dossier(
                reply, notes: notes, cost: dossierCost(run), buildings: buildingAnswers())
        } else {
            checkDossier(reply)
        }
    }

    /// The three checks on the returned text, for the run on screen: possible children's
    /// names, quoted place clues and labels. Their notes are kept beside the reply.
    private func checkDossier(_ reply: GeminiInteraction) {
        guard let run else { return }
        do {
            let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
            let legend = try decode(CloudLegend.self, sentFile("legend.json"))
            var clues: [String: String] = [:]
            for problem in CloudChecks.clueProblems(report: reply.text, pack: pack) {
                switch problem {
                case .noClue(let spot): clues[spot] = "Called confirmed, but no clue was quoted."
                case .notInPack(let spot):
                    clues[spot] = "Called confirmed, but the quoted clue is not in what was sent."
                case .fromAnotherSpot(let spot):
                    clues[spot] =
                        "Called confirmed with a clue from another place's photos."
                }
            }
            let labels = CloudChecks.labelProblems(reply: reply.text, pack: pack)
            let notes = CloudDossier.Notes(
                hidden: CloudChecks.hiddenNames(in: reply.text, legend: legend, sent: pack),
                clues: clues, invented: labels.invented, altered: labels.altered)
            try writePrivately(try JSONEncoder().encode(notes), to: file("dossier.notes.json"))
            dossier = Self.dossier(
                reply, notes: notes, cost: dossierCost(run), buildings: buildingAnswers())
        } catch {
            notice = "The dossier came back, but could not be checked: \(Self.message(error))"
        }
    }

    private static func dossier(
        _ reply: GeminiInteraction, notes: CloudDossier.Notes, cost: Double?,
        buildings: [CloudDossier.Building]
    )
        -> CloudDossier
    {
        CloudDossier(
            text: reply.text, labels: CloudChecks.labels(in: reply.text),
            sources: reply.sources.filter { safeLink($0.url) != nil },
            buildings: buildings, suggestions: suggestions(reply.raw),
            searches: reply.searches.count, cost: cost, notes: notes)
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

    /// The dossier with the Google Maps requests it continued.
    private func dossierCost(_ run: URL) -> Double? {
        guard let cost = jobs.current(run: run, kind: .dossier)?.cost else { return nil }
        return CloudBuildings.read(sentFile("buildings.json")).reduce(cost) {
            $0 + (jobs.current(run: run, kind: .building, spot: $1.spot)?.cost ?? 0)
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

    /// Drops what breaks the rules or names a possible child; asks once for replacements;
    /// then the quiz, scored out of what is left. For the run on screen, at once: nothing
    /// is awaited, so the owner can't open another run halfway.
    private func settleStatements() {
        guard let run, quiz == nil else { return }
        do {
            let asked = jobs.current(run: run, kind: .replacements)
            var kept = try checkedStatements(replacements: asked?.state == .done)
            if kept.count < CloudChecks.wanted && asked == nil {
                let body = try Self.statementsBody(
                    Self.replacementsInput(statementsInput(), kept: kept))
                start(.replacements, mayPayAgain: false, body: body)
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

    /// The statements that pass every check, with the replacements when asked for.
    private func checkedStatements(replacements: Bool) throws -> [CloudChecks.Statement] {
        let first = try GeminiInteraction(json: Data(contentsOf: replyFile(.statements)))
        var kept = try passing(Array(Self.statements(first.text).prefix(CloudChecks.asked)))
        if replacements {
            let more = try GeminiInteraction(json: Data(contentsOf: replyFile(.replacements)))
            kept = try passing(kept + Self.statements(more.text))
        }
        return kept
    }

    /// The statements that break no rule and name no possible child, in order.
    private func passing(_ rows: [CloudChecks.Statement]) throws -> [CloudChecks.Statement] {
        let pack = try String(contentsOf: sentFile("pack.md"), encoding: .utf8)
        let legend = try decode(CloudLegend.self, sentFile("legend.json"))
        let drop = CloudChecks.statementsToDrop(rows, pack: pack, ownerNames: legend.ownerNames)
        let ruled = rows.indices.filter { drop[$0] == nil }.map { rows[$0] }
        let text = ruled.map { $0.text.replacingOccurrences(of: "\n", with: " ") }
            .joined(separator: "\n")
        let hits = CloudChecks.hiddenNames(in: text, legend: legend, sent: pack)
        let named = Set(hits.filter { !$0.alsoNamed }.map { $0.line - 1 })
        return ruled.indices.filter { !named.contains($0) }.map { ruled[$0] }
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
    /// is tried again later. False, deleting nothing, while this run is busy or another copy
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
        let buildings = saved.filter {
            $0.hasPrefix(CloudJob.Kind.building.rawValue + "-") && $0.hasSuffix(".reply.json")
        }
        for name in replies + buildings + ["dossier.notes.json", "quiz.json"] {
            try? FileManager.default.removeItem(at: file(name))
        }
        dossier = nil
        quiz = nil
        blocked = false
        notice = nil
        payAgain = nil
        cleanUpLater()
        return lock
    }

    /// Deletes in the background what Google still stores for any run: with the key a job
    /// was just sent with, or else the saved one.
    private func cleanUpLater(key: String? = nil) {
        guard let key = key ?? ((try? keys.load()) ?? nil) else { return }
        let runner = runner()
        Task.detached { _ = await runner.cleanUp(key: key) }
    }

    // MARK: Files

    /// A file in the cloud folder of the run on screen.
    private func file(_ name: String) -> URL {
        (run ?? URL(fileURLWithPath: "/nonexistent")).appendingPathComponent("cloud/\(name)")
    }
    private func sentFile(_ name: String) -> URL { file("sent/\(name)") }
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
