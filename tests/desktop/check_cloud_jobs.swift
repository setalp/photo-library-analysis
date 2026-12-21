import Foundation

// Step 3: the connection to Gemini against a fake Google on this Mac. No internet and no
// real key. Covers a wrong key, a free key, no credit, no connection, too many requests,
// a block, the time limit, Stop, quitting at every saved point, sleep, two app copies,
// another key, jobs nothing picks up again, and never paying twice without asking.

let key = Fixture.key

struct Quit: Error {}

struct Setup: Sendable {
    let google = FakeGoogle()
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(
        "atlas-cloud-\(UUID().uuidString)")
    var run: URL { root.appendingPathComponent("Runs/RUN-1") }
    var list: CloudJobList { CloudJobList(file: root.appendingPathComponent("CloudJobs.json")) }
    func runner(checkpoint: @escaping @Sendable (String) throws -> Void = { _ in })
        -> CloudJobRunner
    {
        var runner = CloudJobRunner(
            client: GeminiClient(
                base: URL(string: "http://127.0.0.1:9/v1beta")!, transport: google),
            list: list, clock: FakeClock(), pollSeconds: 15)
        runner.checkpoint = checkpoint
        return runner
    }
    let body = try! JSONSerialization.data(withJSONObject: [
        "model": GeminiClient.model, "input": "pack",
    ])
    /// Sends the dossier as the app does, holding the run's lock.
    func send(
        _ runner: CloudJobRunner? = nil, mayPayAgain: Bool = false
    ) async throws -> CloudJobRunner.Outcome {
        let lock = try RunLock(run: run)
        defer { withExtendedLifetime(lock) {} }
        return try await (runner ?? self.runner()).run(
            .dossier, body: body, run: run, key: key, mayPayAgain: mayPayAgain)
    }
    func job() -> CloudJob? { list.current(run: run, kind: .dossier) }
    func cleanUp() { try? FileManager.default.removeItem(at: root) }
}

func expectThrows<E: Error & Equatable>(
    _ expected: E, _ what: String, _ body: () async throws -> Void
) async {
    do {
        try await body()
        preconditionFailure("\(what): no error")
    } catch let error as E {
        precondition(error == expected, "\(what): \(error), not \(expected)")
    } catch {
        preconditionFailure("\(what): \(error)")
    }
}

@main struct CheckCloudJobs {
    static func main() async throws {
        if CommandLine.arguments.count == 3, CommandLine.arguments[1] == "hold-lock" {
            // The second app copy: hold the run's lock until killed.
            let lock = try RunLock(run: URL(fileURLWithPath: CommandLine.arguments[2]))
            print("held")
            fflush(stdout)
            while true { withExtendedLifetime(lock) { _ = sleep(60) } }
        }
        try await finishedJob()
        try await refusals()
        try await noConnectionWhileSending()
        try await blockedReply()
        try await timeLimit()
        try await ownerStops()
        try await quitAtEveryPoint()
        try await sleepAndLostConnection()
        try await twoAppCopies()
        try await failedTryNeedsTheOwner()
        try await deletesAreRetried()
        try await chainDeletedNewestFirst()
        try await keptForTheNextJob()
        try await slotsReusedForTheSameRequestOnly()
        try await unreadableList()
        try await stoppedBeforeSending()
        try await anotherKeysJobs()
        try await releaseWithARunningMapsJob()
        try await runningJobsNothingPicksUp()
        try replacedStaysReplaced()
        try parsing()
        try keyStores()
        print("cloud jobs: all checks passed")
    }

    /// A job list that cannot be read is never written over: it may hold jobs still at
    /// Google. One from an earlier version, missing later fields, still reads.
    static func unreadableList() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        try FileManager.default.createDirectory(
            at: s.list.file.deletingLastPathComponent(), withIntermediateDirectories: true)
        let broken = Data(#"[{"run": "/somewhere", "kind": "a future kind"}]"#.utf8)
        try broken.write(to: s.list.file)
        await expectThrows(CloudJobProblem.unreadableList, "Unreadable list") {
            _ = try await s.send()
        }
        let left = try Data(contentsOf: s.list.file)
        precondition(left == broken, "Left as it was")
        precondition(s.google.count("POST", "/interactions") == 0, "Nothing sent")
        let older = Data(
            #"[{"run":"/r","kind":"dossier","state":"running","id":"j9","started":"2026-11-01T10:00:00Z"}]"#
                .utf8)
        try older.write(to: s.list.file)
        let read = s.list.all()
        precondition(
            read.count == 1 && read[0].id == "j9" && !read[0].deletedAtGoogle && !read[0].replaced
                && read[0].keep == nil, "\(read)")
    }

    /// Stopped before a job began: nothing is recorded as possibly charged, nothing is sent.
    static func stoppedBeforeSending() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        let runner = s.runner()
        let body = s.body
        let run = s.run
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await runner.run(.dossier, body: body, run: run, key: key)
        }
        do {
            _ = try await task.value
            preconditionFailure("Sent after Stop")
        } catch is CancellationError {}
        precondition(s.job() == nil && s.google.count("POST", "/interactions") == 0)
    }

    /// A building job stays at Google for the dossier to continue, under its own spot and
    /// reply file, until it is released; clean-up leaves it alone for two days.
    static func keptForTheNextJob() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("completed", text: "S001 | A tower | A road | An area | A city")]
        let body = try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": "which building",
            "previous_interaction_id": "job0",
        ])
        let runner = s.runner()
        let first = try await runner.run(
            .building, spot: "S001", keep: true, body: body, run: s.run, key: key)
        precondition(
            first.job.keep == true && !first.job.deletedAtGoogle && s.google.deleted.isEmpty)
        precondition(first.job.spot == "S001" && first.job.previous == "job0")
        let saved = s.run.appendingPathComponent("cloud/building-S001.reply.json")
        precondition(FileManager.default.fileExists(atPath: saved.path))
        precondition(s.list.current(run: s.run, kind: .building) == nil, "Found by its spot")
        // Asked again: the saved answer, still kept, nothing paid.
        let again = try await runner.run(
            .building, spot: "S001", keep: true, body: body, run: s.run, key: key)
        precondition(again.job.ref == first.job.ref && s.google.count("POST", "/interactions") == 1)
        let left = await runner.cleanUp(key: key)
        precondition(left == 0 && s.google.deleted.isEmpty, "Clean-up leaves a kept job")
        await runner.release(run: s.run, key: key)
        let released = s.list.current(run: s.run, kind: .building, spot: "S001")!
        precondition(
            released.keep == nil && released.deletedAtGoogle && s.google.deleted == ["job1"])
        // A kept job that fails is deleted at once.
        s.google.polls = [.status("failed")]
        let other = try? await runner.run(
            .building, spot: "S002", keep: true, body: body, run: s.run, key: key)
        let failed = s.list.current(run: s.run, kind: .building, spot: "S002")!
        precondition(other == nil && failed.keep == nil && failed.deletedAtGoogle)
    }

    /// A slot's saved answer is reused only for the same request, whatever order its fields
    /// were written in. Another request in the slot, once the pack is made again in another
    /// order, is sent as new: it was never asked, so the owner is not asked either.
    static func slotsReusedForTheSameRequestOnly() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("completed", text: "An answer.")]
        let model = GeminiClient.model
        let one = Data(#"{"model":"\#(model)","input":"Research R01: one person"}"#.utf8)
        let same = Data(#"{"input":"Research R01: one person","model":"\#(model)"}"#.utf8)
        let other = Data(#"{"model":"\#(model)","input":"Research R01: another person"}"#.utf8)
        let runner = s.runner()
        let first = try await runner.run(.research, spot: "R01", body: one, run: s.run, key: key)
        let again = try await runner.run(.research, spot: "R01", body: same, run: s.run, key: key)
        precondition(again.job.ref == first.job.ref && s.google.count("POST", "/interactions") == 1)
        let next = try await runner.run(.research, spot: "R01", body: other, run: s.run, key: key)
        precondition(next.job.ref != first.job.ref && s.google.count("POST", "/interactions") == 2)
        precondition(s.list.all().first { $0.ref == first.job.ref }?.replaced == true)
        // A failed request is sent again only with the owner's yes; another one needs none.
        s.google.polls = [.status("failed")]
        _ = try? await runner.run(.research, spot: "R02", body: one, run: s.run, key: key)
        s.google.polls = [.status("completed", text: "An answer.")]
        await expectThrows(CloudJobProblem.lastTryEnded("failed"), "The same request") {
            _ = try await runner.run(.research, spot: "R02", body: same, run: s.run, key: key)
        }
        _ = try await runner.run(.research, spot: "R02", body: other, run: s.run, key: key)
        precondition(s.google.count("POST", "/interactions") == 4)
    }

    static func finishedJob() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [
            .status("in_progress"), .status("in_progress"), .status("completed", text: "Report"),
        ]
        let outcome = try await s.send()
        precondition(outcome.interaction.text == "Report")
        precondition(outcome.job.state == .done && outcome.job.deletedAtGoogle)
        precondition(s.google.count("POST", "/interactions") == 1 && s.google.deleted == ["job1"])
        precondition(abs(outcome.job.cost! - (2.0 + 0.1 + 1.0 + 0.7)) < 0.001, "Cost estimate")
        let cloud = s.run.appendingPathComponent("cloud")
        precondition(permissions(cloud) == 0o700)
        precondition(permissions(cloud.appendingPathComponent("dossier.reply.json")) == 0o600)
        precondition(permissions(s.list.file) == 0o600)
        // Asking again uses the saved result and pays nothing.
        let again = try await s.send()
        precondition(
            again.interaction.text == "Report" && s.google.count("POST", "/interactions") == 1)
    }

    static func refusals() async throws {
        let cases: [(Int, String, GeminiProblem)] = [
            (401, #"{"error":{"code":401,"message":"bad"}}"#, .wrongKey),
            (
                400,
                #"{"error":{"code":400,"status":"INVALID_ARGUMENT","message":"API key not valid. Please pass a valid API key."}}"#,
                .wrongKey
            ),
            (
                429,
                #"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"Quota exceeded for metric: generativelanguage.googleapis.com/generate_content_free_tier_requests, limit: 0"}}"#,
                .noBilling
            ),
            (402, #"{"error":{"code":402,"message":"credit"}}"#, .noCredit),
            (
                429, #"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"slow down"}}"#,
                .tooManyRequests
            ),
            (
                403, #"{"error":{"code":403,"status":"PERMISSION_DENIED","message":"no"}}"#,
                .notAllowed
            ),
            (
                400, #"[{"error":{"code":400,"message":"key \#(key) is odd"}}]"#,
                .refused(400, "key [key] is odd")
            ),
        ]
        for (status, body, expected) in cases {
            let s = Setup()
            defer { s.cleanUp() }
            s.google.start = (status, body)
            await expectThrows(expected, "HTTP \(status)") { _ = try await s.send() }
            precondition(s.job()?.state == .refused && s.job()?.cost == 0, "Refused is free")
            // A refused try is not sent again unless the owner says so.
            await expectThrows(
                CloudJobProblem.lastTryEnded(expected.errorDescription!), "Again \(status)"
            ) { _ = try await s.send() }
            precondition(s.google.count("POST", "/interactions") == 1)
        }
    }

    static func noConnectionWhileSending() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.startLost = true
        await expectThrows(GeminiProblem.noConnection, "Lost while sending") {
            _ = try await s.send()
        }
        precondition(s.job()?.state == .starting && s.job()?.id == nil)
        precondition(s.job()?.problem == CloudJob.mayExist, "Noted as maybe at Google")
        // It may have started at Google, so only the owner can send it again.
        await expectThrows(CloudJobProblem.mayHaveBeenCharged, "Resend") { _ = try await s.send() }
        precondition(s.google.count("POST", "/interactions") == 1)
        s.google.startLost = false
        let outcome = try await s.send(mayPayAgain: true)
        precondition(outcome.job.state == .done && s.google.count("POST", "/interactions") == 2)
        let lost = s.list.all().filter(\.replaced)
        precondition(
            lost.count == 1 && lost[0].problem == CloudJob.mayExist, "The lost try is kept, noted")
    }

    static func blockedReply() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("completed", text: "")]
        await expectThrows(GeminiProblem.blocked, "Blocked") { _ = try await s.send() }
        precondition(s.job()?.state == .failed && s.job()?.deletedAtGoogle == true)
        await expectThrows(CloudJobProblem.lastTryEnded("no text"), "Not resent") {
            _ = try await s.send()
        }
        precondition(s.google.count("POST", "/interactions") == 1)
    }

    static func timeLimit() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("in_progress")]
        await expectThrows(CloudJobProblem.tookTooLong(minutes: 75), "75 minutes") {
            _ = try await s.send()
        }
        precondition(s.google.count("POST", "/cancel") == 1, "Cancelled once")
        precondition(s.job()?.state == .cancelled && s.job()?.deletedAtGoogle == true)
        precondition(s.job()?.cost != nil, "Cost of a cancelled job is kept")
    }

    static func ownerStops() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("in_progress")]
        s.google.cancelEnds = false
        let task = Task { try await s.send() }
        while s.google.count("GET") < 3 { try await Task.sleep(for: .milliseconds(1)) }
        task.cancel()
        do {
            _ = try await task.value
            preconditionFailure("Stop did not stop")
        } catch CloudJobProblem.stopped {}
        precondition(s.google.count("POST", "/cancel") == 1 && s.google.deleted == ["job1"])
        precondition(s.job()?.state == .cancelled && s.job()?.deletedAtGoogle == true)
        await expectThrows(CloudJobProblem.lastTryEnded("stopped by you"), "Not resent") {
            _ = try await s.send()
        }
    }

    static func quitAtEveryPoint() async throws {
        for point in ["starting saved", "job number saved", "reply saved", "state saved"] {
            let s = Setup()
            defer { s.cleanUp() }
            s.google.polls = [.status("in_progress"), .status("completed", text: "Report")]
            let quitting = s.runner { if $0 == point { throw Quit() } }
            do {
                _ = try await s.send(quitting)
                preconditionFailure("Did not quit at \(point)")
            } catch is Quit {}
            if point == "starting saved" {
                // Saved, then quit before sending: the app can't know, so it asks.
                precondition(s.google.count("POST", "/interactions") == 0)
                await expectThrows(CloudJobProblem.mayHaveBeenCharged, point) {
                    _ = try await s.send()
                }
                continue
            }
            let outcome = try await s.send()
            precondition(outcome.interaction.text == "Report", point)
            precondition(s.google.count("POST", "/interactions") == 1, "Paid twice after \(point)")
            precondition(
                s.google.deleted.allSatisfy { $0 == "job1" } && s.job()?.deletedAtGoogle == true)
        }
    }

    /// A lost connection, sleep, Google's trouble or rate limit, a reply cut short and a
    /// redirect only mean asking again.
    static func sleepAndLostConnection() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [
            .lost, .lost, .http(503, "{}"),
            .http(429, #"{"error":{"code":429,"status":"RESOURCE_EXHAUSTED","message":"slow"}}"#),
            .http(200, "not json"), .http(302, ""), .status("in_progress"),
            .status("completed", text: "R"),
        ]
        let seen = Seen()
        let outcome = try await s.runner().run(
            .dossier, body: s.body, run: s.run, key: key, progress: { seen.add($0) })
        precondition(outcome.job.state == .done && s.google.count("POST", "/interactions") == 1)
        precondition(seen.all.contains { !$0.connected } && seen.all.last!.connected)
    }

    static func twoAppCopies() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        var other: RunLock? = try RunLock(run: s.run)
        await expectThrows(CloudJobProblem.otherCopy, "Two copies") { _ = try await s.send() }
        precondition(s.google.count("POST", "/interactions") == 0 && other != nil)
        other = nil
        _ = try await s.send()
        try await anotherProcess()
    }

    /// The lock is a file lock: another process holding it stops this one, and a copy that
    /// crashes leaves nothing behind.
    static func anotherProcess() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        let copy = Process()
        copy.executableURL = URL(fileURLWithPath: CommandLine.arguments[0])
        copy.arguments = ["hold-lock", s.run.path]
        let out = Pipe()
        copy.standardOutput = out
        try copy.run()
        let said = String(decoding: out.fileHandleForReading.availableData, as: UTF8.self)
        precondition(said.hasPrefix("held"), "The other process holds the lock")
        await expectThrows(CloudJobProblem.otherCopy, "Another process") { _ = try await s.send() }
        precondition(s.google.count("POST", "/interactions") == 0)
        kill(copy.processIdentifier, SIGKILL)
        copy.waitUntilExit()
        _ = try await s.send()
    }

    static func failedTryNeedsTheOwner() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("failed")]
        await expectThrows(CloudJobProblem.lastTryEnded("failed"), "Failed") {
            _ = try await s.send()
        }
        await expectThrows(CloudJobProblem.lastTryEnded("failed"), "Asks") {
            _ = try await s.send()
        }
        precondition(s.google.count("POST", "/interactions") == 1)
        s.google.polls = [.status("completed", text: "R")]
        _ = try await s.send(mayPayAgain: true)
        precondition(s.google.count("POST", "/interactions") == 2)
    }

    static func deletesAreRetried() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.deleteStatus = 500
        let outcome = try await s.send()
        precondition(outcome.job.state == .done && !outcome.job.deletedAtGoogle)
        precondition(s.job()?.deleteProblem?.contains("500") == true, "The failure is recorded")
        s.google.deleteStatus = 200
        let left = await s.runner().cleanUp(key: key)
        precondition(left == 0 && s.job()?.deletedAtGoogle == true && s.job()?.deleteProblem == nil)
        // Google no longer having it counts as deleted.
        let t = Setup()
        defer { t.cleanUp() }
        t.google.deleteStatus = 404
        let gone = try await t.send().job.deletedAtGoogle
        precondition(gone)
    }

    /// Google Maps requests continue one another: their copies are deleted newest first, so
    /// a request goes before the one it continues. A delete that fails is recorded on the
    /// job, and clean-up tries again, newest first too.
    static func chainDeletedNewestFirst() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [.status("completed", text: "S001 | A tower | A road | An area | A city")]
        let runner = s.runner()
        var previous: String?
        for spot in ["S001", "S002", "S003"] {
            var request: [String: Any] = ["model": GeminiClient.model, "input": "which building"]
            request["previous_interaction_id"] = previous
            let outcome = try await runner.run(
                .building, spot: spot, keep: true,
                body: try JSONSerialization.data(withJSONObject: request), run: s.run, key: key)
            previous = outcome.job.id
        }
        s.google.deleteStatus = 500
        await runner.release(run: s.run, key: key)
        precondition(s.google.deleted == ["job3", "job2", "job1"], "\(s.google.deleted)")
        let failed = s.list.all()
        precondition(
            failed.count == 3
                && failed.allSatisfy {
                    $0.keep == nil && !$0.deletedAtGoogle
                        && $0.deleteProblem?.contains("500") == true
                }, "Each failure is recorded: \(failed)")
        s.google.deleteStatus = 200
        let left = await runner.cleanUp(key: key)
        precondition(left == 0, "\(left) left")
        precondition(s.google.deleted.suffix(3) == ["job3", "job2", "job1"], "Newest first again")
        precondition(s.list.all().allSatisfy { $0.deletedAtGoogle && $0.deleteProblem == nil })
    }

    /// The key changed between sending and deleting: only the key a job was sent with polls
    /// or deletes it, as another key's project would answer "not found", which reads as
    /// gone. The fake Google refuses to run on a request with any other key.
    static func anotherKeysJobs() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        let other = "another-fake-key-0123456789abcdef"
        s.google.deleteStatus = 500
        let sent = try await s.send()
        precondition(sent.job.keyHash == CloudJob.keyHash(key) && !sent.job.deletedAtGoogle)
        let list = try String(contentsOf: s.list.file, encoding: .utf8)
        precondition(!list.contains(key), "Only a hash of the key is kept")
        let deletes = s.google.deleted.count
        let left = await s.runner().cleanUp(key: other)
        precondition(left == 1 && s.google.deleted.count == deletes, "Left for its own key")
        precondition(s.job()?.deletedAtGoogle == false)
        s.google.deleteStatus = 200
        let none = await s.runner().cleanUp(key: key)
        precondition(none == 0 && s.job()?.deletedAtGoogle == true)
        // A job still running is not picked up with another key.
        let t = Setup()
        defer { t.cleanUp() }
        t.google.polls = [.status("in_progress"), .status("completed", text: "Report")]
        do {
            _ = try await t.send(t.runner { if $0 == "job number saved" { throw Quit() } })
            preconditionFailure("Did not quit")
        } catch is Quit {}
        let lock = try RunLock(run: t.run)
        defer { withExtendedLifetime(lock) {} }
        await expectThrows(CloudJobProblem.otherKey, "Another key") {
            _ = try await t.runner().run(.dossier, body: t.body, run: t.run, key: other)
        }
        precondition(t.job()?.state == .running && t.job()?.deletedAtGoogle == false)
        precondition(t.google.count("GET") == 0, "Never polled with another key")
        let outcome = try await t.runner().run(.dossier, body: t.body, run: t.run, key: key)
        precondition(outcome.interaction.text == "Report")
    }

    /// A Google Maps request whose poll was refused is left running, and nothing picks it up
    /// again: releasing the chain marks it replaced, so clean-up deletes it even when the
    /// release's own delete failed.
    static func releaseWithARunningMapsJob() async throws {
        let s = Setup()
        defer { s.cleanUp() }
        s.google.polls = [
            .http(403, #"{"error":{"code":403,"status":"PERMISSION_DENIED","message":"no"}}"#)
        ]
        let body = try JSONSerialization.data(withJSONObject: [
            "model": GeminiClient.model, "input": "which building",
        ])
        let runner = s.runner()
        let refused = try? await runner.run(
            .building, spot: "S001", keep: true, body: body, run: s.run, key: key)
        let job = { s.list.all().first { $0.spot == "S001" }! }
        precondition(refused == nil && job().state == .running && job().keep == true)
        s.google.deleteStatus = 500
        await runner.release(run: s.run, key: key)
        precondition(job().replaced && job().keep == nil && !job().deletedAtGoogle, "\(job())")
        s.google.deleteStatus = 200
        let left = await runner.cleanUp(key: key)
        precondition(left == 0 && job().deletedAtGoogle, "\(job())")
    }

    /// A job left running that nothing will pick up again is deleted by clean-up: one a day
    /// old, or one whose run folder is gone. A younger one is left for the app.
    static func runningJobsNothingPicksUp() async throws {
        for gone in [false, true] {
            let s = Setup()
            defer { s.cleanUp() }
            s.google.polls = [.status("in_progress")]
            do {
                _ = try await s.send(s.runner { if $0 == "job number saved" { throw Quit() } })
                preconditionFailure("Did not quit")
            } catch is Quit {}
            let young = await s.runner().cleanUp(key: key)
            precondition(young == 0 && s.google.deleted.isEmpty, "Left for the app")
            var runner = s.runner()
            if gone {
                try FileManager.default.removeItem(at: s.run)
            } else {
                let later = FakeClock()
                try await later.sleep(seconds: 86_400)
                runner.clock = later
            }
            let left = await runner.cleanUp(key: key)
            precondition(left == 0 && s.google.deleted == ["job1"], "Gone: \(gone)")
            precondition(s.job()?.deletedAtGoogle == true)
        }
    }

    /// Saving a job's whole copy never brings back a job another task marked replaced, nor
    /// one deleted at Google.
    static func replacedStaysReplaced() throws {
        let s = Setup()
        defer { s.cleanUp() }
        var job = CloudJob(
            run: s.run.path, kind: .dossier, state: .running, started: Date())
        try s.list.save(job)
        try s.list.update(job.ref) {
            $0.markReplaced()
            $0.deletedAtGoogle = true
        }
        job.state = .done
        try s.list.save(job)
        let saved = s.list.all()[0]
        precondition(saved.state == .done && saved.replaced && saved.deletedAtGoogle, "\(saved)")
    }

    static func parsing() throws {
        // The report is the last run of model output; thinking can split it.
        let object: [String: Any] = [
            "id": "j", "status": "completed",
            "steps": [
                ["type": "model_output", "content": [["type": "text", "text": "plan"]]],
                ["type": "url_context_call", "arguments": ["urls": ["https://example.org/p"]]],
                ["type": "model_output", "content": [["type": "text", "text": "Part one. "]]],
                ["type": "thought"],
                [
                    "type": "model_output",
                    "content": [
                        [
                            "type": "text", "text": "Part two.",
                            "annotations": [
                                ["type": "url_citation", "url": "https://a.example", "title": "A"],
                                ["type": "url_citation", "url": "https://a.example", "title": "A"],
                            ],
                        ]
                    ],
                ],
            ],
        ]
        let parsed = try GeminiInteraction(json: JSONSerialization.data(withJSONObject: object))
        precondition(parsed.text == "Part one. Part two.", parsed.text)
        precondition(parsed.sources == [.init(title: "A", url: "https://a.example")])
        precondition(parsed.searches == ["https://example.org/p"] && parsed.usable)
    }

    static func keyStores() throws {
        do {
            _ = try KeyStoreProblem.check("not a key")
            preconditionFailure("A pasted sentence passed")
        } catch KeyStoreProblem.notLikeAKey {}
        let trimmed = try KeyStoreProblem.check("  \(key)\n")
        precondition(trimmed == key, "Kept without spaces")
        // The real Keychain, only when asked: it touches the login keychain.
        if ProcessInfo.processInfo.environment["ATLAS_KEYCHAIN_TEST"] == "1" {
            let suite = "atlas-keychain-check-\(UUID().uuidString)"
            let store = KeychainStore(
                service: "Library Atlas check \(UUID().uuidString)", suite: suite)
            precondition(try! store.load() == nil)
            try store.save(key)
            precondition(try! store.load() == key)
            try store.save(key + "x")
            precondition(try! store.load() == key + "x")
            try store.delete()
            precondition(try! store.load() == nil)
            UserDefaults().removePersistentDomain(forName: suite)
            print("cloud jobs: real Keychain checked")
        }
    }
}

final class Seen: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [CloudJobRunner.Progress] = []
    func add(_ item: CloudJobRunner.Progress) { lock.withLock { items.append(item) } }
    var all: [CloudJobRunner.Progress] { lock.withLock { items } }
}
