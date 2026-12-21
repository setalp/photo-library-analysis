import CryptoKit
import Darwin
import Foundation

/// One paid request to Google for one run, remembered across app launches.
struct CloudJob: Codable, Equatable, Sendable {
    enum Kind: String, Codable, Sendable {
        /// Google Maps naming one home's or workplace's building, before the dossier.
        case building
        /// Web research about one person the owner named, after the buildings and before
        /// the dossier.
        case research
        case dossier, statements, replacements
    }
    enum State: String, Codable, Sendable {
        /// Saved before sending. With no job number after it, Google may or may not have
        /// started (and charged for) the job, so the owner is asked before sending again.
        case starting
        case running
        case done
        /// Ended without a usable result; `problem` says why.
        case failed
        /// Google refused before starting, so nothing was charged.
        case refused
        /// Stopped by the owner, or after the time limit.
        case cancelled
    }
    var ref = UUID()
    var run: String
    var kind: Kind
    var state: State
    var id: String?
    var started: Date
    var finished: Date?
    var cost: Double?
    var deletedAtGoogle = false
    var cancelRequested = false
    var problem: String?
    /// Why the last delete at Google failed; cleared once it is deleted. Retried by
    /// `cleanUp`.
    var deleteProblem: String?
    /// A later try took this one's place; kept so its Google copy is still deleted.
    var replaced = false
    /// The spot a building job is about (S001 and so on), or the person a research job is
    /// about (R01 and so on).
    var spot: String?
    /// The job this one continues, in one conversation at Google.
    var previous: String?
    /// Google keeps this job's copy for a later one to continue; `release` deletes it.
    var keep: Bool?
    /// A short hash of the key the job was sent with, never the key itself: only that key's
    /// Google project has the job, so only that key polls or deletes it.
    var keyHash: String?
    /// A short hash of the request a building or research job sent: its slot (S001, R01)
    /// is numbered in the engine's order, which changes when the pack is made again, so a
    /// saved answer is reused only for the same request.
    var asked: String?

    /// The note on a job sent with no job number back: it can't be deleted from here.
    static let mayExist =
        "sent, but no job number came back: it may exist at Google, where the app can't delete it"

    static func keyHash(_ key: String) -> String {
        shortHash(Data(key.utf8))
    }

    /// The same for the same request, whatever order its fields were written in; nil for
    /// one that is not JSON.
    static func requestHash(_ body: Data) -> String? {
        guard let object = try? JSONSerialization.jsonObject(with: body),
            let canonical = try? JSONSerialization.data(
                withJSONObject: object, options: [.sortedKeys])
        else { return nil }
        return shortHash(canonical)
    }

    private static func shortHash(_ data: Data) -> String {
        SHA256.hash(data: data).prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    /// Whether `key` may poll or delete this job. Another key's project would answer "not
    /// found", which reads as gone. A job saved before hashes were kept may be tried with any.
    func sentWith(_ key: String) -> Bool {
        keyHash.map { $0 == Self.keyHash(key) } ?? true
    }

    /// A later try takes this one's place. One that may have started with no job number
    /// back may still exist at Google, so that is noted.
    mutating func markReplaced() {
        replaced = true
        if state == .starting { problem = problem ?? Self.mayExist }
    }

    init(run: String, kind: Kind, state: State, started: Date) {
        self.run = run
        self.kind = kind
        self.state = state
        self.started = started
    }

    /// Fields added in later versions read as their defaults, so an older list still reads.
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        ref = try c.decodeIfPresent(UUID.self, forKey: .ref) ?? UUID()
        run = try c.decode(String.self, forKey: .run)
        kind = try c.decode(Kind.self, forKey: .kind)
        state = try c.decode(State.self, forKey: .state)
        id = try c.decodeIfPresent(String.self, forKey: .id)
        started = try c.decode(Date.self, forKey: .started)
        finished = try c.decodeIfPresent(Date.self, forKey: .finished)
        cost = try c.decodeIfPresent(Double.self, forKey: .cost)
        deletedAtGoogle = try c.decodeIfPresent(Bool.self, forKey: .deletedAtGoogle) ?? false
        cancelRequested = try c.decodeIfPresent(Bool.self, forKey: .cancelRequested) ?? false
        problem = try c.decodeIfPresent(String.self, forKey: .problem)
        deleteProblem = try c.decodeIfPresent(String.self, forKey: .deleteProblem)
        replaced = try c.decodeIfPresent(Bool.self, forKey: .replaced) ?? false
        spot = try c.decodeIfPresent(String.self, forKey: .spot)
        previous = try c.decodeIfPresent(String.self, forKey: .previous)
        keep = try c.decodeIfPresent(Bool.self, forKey: .keep)
        keyHash = try c.decodeIfPresent(String.self, forKey: .keyHash)
        asked = try c.decodeIfPresent(String.self, forKey: .asked)
    }
}

enum CloudJobProblem: Error, Equatable, LocalizedError {
    case otherCopy
    case mayHaveBeenCharged
    case lastTryEnded(String)
    case stopped
    case tookTooLong(minutes: Int)
    /// The app is quitting: the job keeps running at Google and is picked up next time.
    case leftRunning
    /// The job list exists but could not be read; it is never overwritten.
    case unreadableList
    /// The job was sent with another Gemini key, whose Google project alone has it.
    case otherKey

    var errorDescription: String? {
        switch self {
        case .otherCopy:
            "Another copy of Library Atlas is already working on this run."
        case .mayHaveBeenCharged:
            "The last request was sent but no job number came back, so Google may have "
                + "started it and charged for it. Send it again?"
        case .lastTryEnded(let problem):
            "The last try ended without a result (\(problem)). Pay for another try?"
        case .stopped: "Stopped. Google's copy is being deleted."
        case .tookTooLong(let minutes):
            "Google took over \(minutes) minutes, so the job was stopped."
        case .leftRunning: "Still running at Google; picked up at the next launch."
        case .unreadableList:
            "The list of jobs sent to Google could not be read, so nothing more is sent. "
                + "It is CloudJobs.json in Library Atlas's Application Support folder."
        case .otherKey:
            "This request was sent with another Gemini key, and only that key can pick it up or "
                + "delete it at Google. Use that key again to go on."
        }
    }
}

/// The job list, kept outside the runs so a new run or a removed folder never loses a
/// paid result or leaves Google's copy undeleted. Readable only by this user.
final class CloudJobList: @unchecked Sendable {
    let file: URL
    private let mutex = NSLock()

    init(file: URL = CloudJobList.defaultFile) { self.file = file }

    static var defaultFile: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("LibraryAtlas/CloudJobs.json")
    }

    /// Empty when the list cannot be read; `change` then refuses to write over it.
    func all() -> [CloudJob] {
        mutex.lock()
        defer { mutex.unlock() }
        return (try? read()) ?? []
    }

    /// The live job of this kind for this run (and spot), if any.
    func current(run: URL, kind: CloudJob.Kind, spot: String? = nil) -> CloudJob? {
        all().last {
            $0.run == run.standardizedFileURL.path && $0.kind == kind && $0.spot == spot
                && !$0.replaced
        }
    }

    /// Adds the job, or writes this copy over the saved one with the same `ref`. What another
    /// task may have set meanwhile never goes back: a job replaced stays replaced, and one
    /// deleted at Google stays deleted. Other app copies are kept out by a lock file while
    /// the list is read and written.
    func save(_ job: CloudJob) throws {
        try change { jobs in
            guard let i = jobs.firstIndex(where: { $0.ref == job.ref }) else {
                jobs.append(job)
                return
            }
            let saved = jobs[i]
            jobs[i] = job
            jobs[i].replaced = saved.replaced || job.replaced
            if saved.deletedAtGoogle {
                jobs[i].deletedAtGoogle = true
                jobs[i].deleteProblem = nil
            }
        }
    }

    /// Changes only the fields `edit` touches, so work on another copy of the job is kept.
    func update(_ ref: UUID, _ edit: (inout CloudJob) -> Void) throws {
        try change { jobs in
            if let i = jobs.firstIndex(where: { $0.ref == ref }) { edit(&jobs[i]) }
        }
    }

    func change(_ edit: (inout [CloudJob]) -> Void) throws {
        mutex.lock()
        defer { mutex.unlock() }
        try FileManager.default.createDirectory(
            at: file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let lock = open(file.path + ".lock", O_CREAT | O_RDWR, 0o600)
        guard lock >= 0 else { throw CocoaError(.fileWriteNoPermission) }
        defer { close(lock) }
        flock(lock, LOCK_EX)
        defer { flock(lock, LOCK_UN) }
        // A list that cannot be read is never replaced: it may hold jobs still at Google.
        var jobs = try read()
        edit(&jobs)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        encoder.dateEncodingStrategy = .iso8601
        try writePrivately(try encoder.encode(jobs), to: file)
    }

    private func read() throws -> [CloudJob] {
        guard FileManager.default.fileExists(atPath: file.path) else { return [] }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        do {
            return try decoder.decode([CloudJob].self, from: Data(contentsOf: file))
        } catch {
            throw CloudJobProblem.unreadableList
        }
    }
}

/// Writes a whole file readable only by this user, never half written.
func writePrivately(_ data: Data, to file: URL) throws {
    let part = file.appendingPathExtension("part")
    try? FileManager.default.removeItem(at: part)
    guard
        FileManager.default.createFile(
            atPath: part.path, contents: data, attributes: [.posixPermissions: 0o600])
    else { throw CocoaError(.fileWriteNoPermission) }
    _ = try FileManager.default.replaceItemAt(file, withItemAt: part)
    try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: file.path)
}

/// The run's private `cloud` folder, where results are saved.
func cloudFolder(_ run: URL) throws -> URL {
    let folder = run.appendingPathComponent("cloud", isDirectory: true)
    try FileManager.default.createDirectory(
        at: folder, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
    try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: folder.path)
    return folder
}

/// One app copy at a time per run. Held while a job is sent or watched, and while the run's
/// cloud files are made or deleted; taken without waiting.
final class RunLock: @unchecked Sendable {
    /// The lock file in the run's cloud folder; never deleted, or two copies could hold it.
    static let file = "lock"
    private let descriptor: Int32

    init(run: URL) throws {
        let path = try cloudFolder(run).appendingPathComponent(Self.file).path
        descriptor = open(path, O_CREAT | O_RDWR, 0o600)
        guard descriptor >= 0 else { throw CocoaError(.fileWriteNoPermission) }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0 else {
            close(descriptor)
            throw CloudJobProblem.otherCopy
        }
    }
    deinit {
        flock(descriptor, LOCK_UN)
        close(descriptor)
    }
}

/// Time, replaceable in tests.
protocol CloudClock: Sendable {
    func now() -> Date
    func sleep(seconds: Double) async throws
}
struct SystemClock: CloudClock {
    func now() -> Date { Date() }
    func sleep(seconds: Double) async throws { try await Task.sleep(for: .seconds(seconds)) }
}

/// Sends one job, or picks up the one already sent, and watches it to the end. Before each
/// request the state is saved first, so quitting at any point never loses a job or pays
/// twice: a job that may have started is sent again only with `mayPayAgain`, which the
/// caller passes when the owner said so, or for the small requests before the dossier
/// (Google Maps, research about one person).
struct CloudJobRunner: Sendable {
    struct Progress: Sendable, Equatable {
        var minutes: Int
        var connected: Bool
    }
    struct Outcome: Sendable {
        var interaction: GeminiInteraction
        var job: CloudJob
    }

    let client: GeminiClient
    let list: CloudJobList
    var clock: any CloudClock = SystemClock()
    var pollSeconds = 15.0
    var limitMinutes = 75.0
    /// Tests stop here to imitate quitting the app after each saved step.
    var checkpoint: @Sendable (String) throws -> Void = { _ in }
    /// True once the app is quitting: watching ends, and nothing is cancelled at Google.
    var leaving: @Sendable () -> Bool = { false }

    /// `keep` leaves a finished job's copy at Google, for a later job to continue. The
    /// caller holds the run's `RunLock`, for several jobs in a row.
    func run(
        _ kind: CloudJob.Kind, spot: String? = nil, keep: Bool = false, body: Data,
        run folder: URL, key: String, mayPayAgain: Bool = false,
        progress: @escaping @Sendable (Progress) -> Void = { _ in }
    ) async throws -> Outcome {
        // Stopped before this job began: nothing is recorded, nothing is sent.
        try Task.checkCancellation()
        let path = folder.standardizedFileURL.path
        let asked = spot == nil ? nil : CloudJob.requestHash(body)
        var job = list.current(run: folder, kind: kind, spot: spot)
        // The slot's job asked something else, before the pack was made again: it is not
        // this request's to reuse or to pay for again, so this one is sent as new. One still
        // running is deleted by `cleanUp`.
        if var other = job, spot != nil, other.asked != asked {
            if other.state != .running && other.sentWith(key) {
                try? await forget(&other, key: key)
            }
            other.markReplaced()
            try list.save(other)
            job = nil
        }
        if let job, job.state == .running, !job.sentWith(key) { throw CloudJobProblem.otherKey }
        if var earlier = job, earlier.state != .running {
            if earlier.state == .done,
                let saved = Self.usableReply(try replyFile(folder, kind, spot))
            {
                if !keep { try? await forget(&earlier, key: key) }
                return Outcome(interaction: saved, job: earlier)
            }
            if earlier.id != nil && !earlier.deletedAtGoogle {
                try? await forget(&earlier, key: key)
            }
            guard mayPayAgain else {
                throw earlier.state == .starting
                    ? CloudJobProblem.mayHaveBeenCharged
                    : CloudJobProblem.lastTryEnded(earlier.problem ?? earlier.state.rawValue)
            }
            earlier.markReplaced()
            try list.save(earlier)
            job = nil
        }
        var current: CloudJob
        if let job {
            current = job
        } else {
            // An unreadable request is never recorded as possibly started.
            guard let request = try? JSONSerialization.jsonObject(with: body) as? [String: Any]
            else { throw GeminiProblem.unreadable }
            // The last moment before paying: Stop or quitting meanwhile sends nothing.
            try Task.checkCancellation()
            if leaving() { throw CloudJobProblem.leftRunning }
            current = CloudJob(run: path, kind: kind, state: .starting, started: clock.now())
            current.spot = spot
            current.previous = request["previous_interaction_id"] as? String
            current.keep = keep ? true : nil
            current.keyHash = CloudJob.keyHash(key)
            current.asked = asked
            try list.save(current)
            try checkpoint("starting saved")
            do {
                // Sent outside the task, so Stop never cuts a request Google may already
                // have: the job number comes back, and Stop then cancels and deletes it.
                let client = client
                current.id = try await Task.detached {
                    let request = try JSONSerialization.jsonObject(with: body) as? [String: Any]
                    return try await client.start(key, body: request ?? [:])
                }.value
            } catch let problem as GeminiProblem {
                switch problem {
                case .noConnection, .googleTrouble, .unreadable:
                    // It may or may not have started; "starting" makes the owner decide.
                    current.problem = CloudJob.mayExist
                    try? list.save(current)
                    throw problem
                default:
                    current.state = .refused
                    current.cost = 0
                    current.problem = problem.errorDescription
                    current.finished = clock.now()
                    try list.save(current)
                    throw problem
                }
            }
            current.state = .running
            try list.save(current)
            try checkpoint("job number saved")
        }
        let reply = try await watch(&current, key: key, progress: progress)
        try writePrivately(reply.raw, to: try replyFile(folder, kind, spot))
        try checkpoint("reply saved")
        current.finished = clock.now()
        current.cost = reply.usage?.cost
        if reply.usable {
            current.state = .done
        } else if reply.status == "cancelled" || current.cancelRequested {
            current.state = .cancelled
            current.problem = "stopped after \(Int(limitMinutes)) minutes"
        } else {
            current.state = .failed
            current.problem = reply.status == "completed" ? "no text" : reply.status
        }
        // Only a finished job that is kept stays at Google.
        if current.state != .done { current.keep = nil }
        try list.save(current)
        try checkpoint("state saved")
        // A failed delete leaves `deletedAtGoogle` false for `cleanUp` to retry.
        if current.keep != true { try? await forget(&current, key: key) }
        switch current.state {
        case .done: return Outcome(interaction: reply, job: current)
        case .cancelled: throw CloudJobProblem.tookTooLong(minutes: Int(limitMinutes))
        default:
            throw reply.status == "completed"
                ? GeminiProblem.blocked : CloudJobProblem.lastTryEnded(reply.status)
        }
    }

    /// Polls to the end. A lost connection, sleep, or a passing problem at Google only means
    /// trying again; the owner's Stop cancels the job at Google and deletes its copy.
    private func watch(
        _ job: inout CloudJob, key: String, progress: @Sendable (Progress) -> Void
    ) async throws -> GeminiInteraction {
        guard let id = job.id else { throw GeminiProblem.unreadable }
        while true {
            var reply: GeminiInteraction?
            if leaving() { throw CloudJobProblem.leftRunning }
            do {
                try Task.checkCancellation()
                reply = try await client.poll(key, id: id)
            } catch is CancellationError {
                try await stop(&job, key: key)
            } catch let problem as GeminiProblem where problem.passing {
                reply = nil
            } catch GeminiProblem.gone {
                job.state = .failed
                job.problem = "Google no longer has the job"
                job.deletedAtGoogle = true
                try list.save(job)
                throw GeminiProblem.gone
            }
            if let reply, reply.finished { return reply }
            let minutes = Int(clock.now().timeIntervalSince(job.started) / 60)
            progress(Progress(minutes: minutes, connected: reply != nil))
            if Double(minutes) >= limitMinutes && !job.cancelRequested {
                if (try? await client.cancel(key, id: id)) != nil {
                    job.cancelRequested = true
                    try list.save(job)
                }
            }
            do {
                try await clock.sleep(seconds: pollSeconds)
            } catch is CancellationError {
                try await stop(&job, key: key)
            }
        }
    }

    /// The owner pressed Stop: cancel and delete at Google, outside the cancelled task.
    private func stop(_ job: inout CloudJob, key: String) async throws -> Never {
        let snapshot = job
        let client = client
        let ended = await Task.detached { () -> CloudJob in
            var job = snapshot
            if let id = job.id {
                if (try? await client.cancel(key, id: id)) != nil { job.cancelRequested = true }
                if let last = try? await client.poll(key, id: id) { job.cost = last.usage?.cost }
                if (try? await client.delete(key, id: id)) != nil { job.deletedAtGoogle = true }
            }
            return job
        }.value
        job = ended
        job.state = .cancelled
        job.problem = "stopped by you"
        job.finished = clock.now()
        try list.save(job)
        throw CloudJobProblem.stopped
    }

    /// Deletes Google's copy. A failure is recorded on the job, for `cleanUp` to retry; one
    /// sent with another key is left for that key.
    private func forget(_ job: inout CloudJob, key: String) async throws {
        guard let id = job.id, !job.deletedAtGoogle else { return }
        guard job.sentWith(key) else { throw CloudJobProblem.otherKey }
        do {
            try await client.delete(key, id: id)
        } catch {
            let problem = (error as? GeminiProblem)?.errorDescription ?? "\(error)"
            job.deleteProblem = problem
            try? list.update(job.ref) { $0.deleteProblem = problem }
            throw error
        }
        job.deletedAtGoogle = true
        job.deleteProblem = nil
        try list.update(job.ref) {
            $0.deletedAtGoogle = true
            $0.deleteProblem = nil
        }
    }

    /// Deletes the copies still stored at Google, for any run, that `key` can delete: every
    /// job's but one still running that the app will pick up again (not replaced, under a
    /// day old, its run still there), and one kept for a later job, which stays for up to
    /// two days. Newest first, so a request goes before the one it continues. Returns how
    /// many it tried and could not delete, those sent with another key included.
    func cleanUp(key: String) async -> Int {
        var left = 0
        for var job in list.all().reversed() where job.id != nil && !job.deletedAtGoogle {
            let age = clock.now().timeIntervalSince(job.started)
            if job.state == .running && !job.replaced && age < 86_400
                && FileManager.default.fileExists(atPath: job.run)
            {
                continue
            }
            if job.keep == true && !job.replaced && age < 2 * 86_400 { continue }
            if (try? await forget(&job, key: key)) == nil { left += 1 }
        }
        return left
    }

    /// The later job has ended: Google's copies of the jobs kept for it are deleted, the
    /// later links first. A delete that fails is recorded, and retried by `cleanUp`. One
    /// still running, its poll refused say, is never picked up again, so it is marked
    /// replaced for `cleanUp` to delete.
    func release(run folder: URL, key: String) async {
        let path = folder.standardizedFileURL.path
        for var job in list.all().reversed() where job.run == path && job.keep == true {
            let abandoned = job.state == .running
            job.keep = nil
            if abandoned { job.markReplaced() }
            try? list.update(job.ref) {
                $0.keep = nil
                if abandoned { $0.markReplaced() }
            }
            try? await forget(&job, key: key)
        }
    }

    /// "dossier.reply.json"; a building job's is "building-S001.reply.json".
    static func replyName(_ kind: CloudJob.Kind, _ spot: String? = nil) -> String {
        kind.rawValue + (spot.map { "-" + $0 } ?? "") + ".reply.json"
    }
    private func replyFile(_ run: URL, _ kind: CloudJob.Kind, _ spot: String? = nil) throws -> URL {
        try cloudFolder(run).appendingPathComponent(Self.replyName(kind, spot))
    }
    /// A saved reply with text in it, or nil.
    static func usableReply(_ file: URL) -> GeminiInteraction? {
        guard let data = try? Data(contentsOf: file),
            let reply = try? GeminiInteraction(json: data), reply.usable
        else { return nil }
        return reply
    }
}
