import Foundation

// Steps 4 to 6 against a made-up run, a fake engine and a fake Google: what the finish
// screen offers, the key, setup, the exact text sent, the dossier and its notes, the
// statements with one request for replacements, the quiz, and starting again.

@main struct CheckCloudFlow {
    @MainActor static func main() async throws {
        try await offeredOnlyWithAnOwner()
        try await wholeFlow()
        try await spareStatements()
        try await quitWhileWriting()
        try await stopAndPayAgain()
        try await blockedDossier()
        try await buildingsFirst()
        try await aPlaceThatFailsIsLeftOut()
        try await quitWhileNaming()
        try await stopWhileNaming()
        try await stopWhileStarting()
        try await quitAfterTheOwnersYes()
        try await anotherCopyMidChain()
        try await anotherCopyHoldsTheRun()
        try await anotherRunOpenedMeanwhile()
        try await anotherRunWaitsItsTurn()
        try await noDossierOverASavedOne()
        try await forgettingTheKeyWarns()
        try choicesFile()
        statementParsing()
        print("Cloud flow checks passed.")
    }

    @MainActor static func offeredOnlyWithAnOwner() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = world.model()
        model.prepare(run: world.run, offered: false)
        precondition(model.stage == .hidden, "No owner or another version: nothing offered")
        precondition(world.keys.loads == 0, "The Keychain is not read for a run not offered")
        await model.build()
        precondition(world.engine.calls.isEmpty && model.preview == nil, "Nothing read")
        model.prepare(run: nil, offered: true)
        precondition(model.stage == .hidden)
        model.prepare(run: world.run, offered: true)
        precondition(model.stage == .needsKey)
        // Opening a run that is not offered writes nothing into it.
        let other = try world.otherRun()
        model.prepare(run: other, offered: false)
        await model.build()
        precondition(
            !FileManager.default.fileExists(atPath: other.appendingPathComponent("cloud").path),
            "Nothing written into a run not offered")
    }

    @MainActor static func wholeFlow() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = world.model()
        model.prepare(run: world.run, offered: true)

        // The key: a pasting mistake, a wrong key, then the right one.
        let malformed = await model.saveKey("not a key")
        precondition(!malformed)
        precondition(world.google.requests.isEmpty, "A malformed key is never sent")
        let wrong = await model.saveKey("wrong-key-0123456789abcdef")
        precondition(!wrong)
        precondition(model.notice != nil, "A wrong key is explained")
        let kept = try world.keys.load()
        precondition(kept == nil, "A refused key is not saved")
        let right = await model.saveKey("  \(Fixture.key)\n")
        precondition(right)
        precondition(model.stage == .ready && model.keySaved)
        let check = world.google.requests.last!
        precondition(check.body["store"] as? Bool == false, "The key check is never stored")
        precondition(
            (check.body["input"] as? String)?.contains("ready") == true,
            "The key check holds no personal data")

        // Setup: the exact text, the only input being the key. Closing setup during the
        // first reading stops it, with nothing to tell.
        let closed = Task { await model.build() }
        closed.cancel()
        await closed.value
        precondition(model.notice == nil && model.preview == nil, "Closed: no notice")
        model.createDossier()
        precondition(world.google.started("dossier").isEmpty, "Never sent before the text is made")
        model.notice = "An earlier problem"
        await model.build()
        precondition(model.notice == nil, "A reading that works clears the notice")
        precondition(
            world.engine.calls.map { $0[0] } == ["cloud-pack", "cloud-pack"],
            "One reading of the run each time: \(world.engine.calls.map { $0[0] })")
        precondition(model.previewCurrent)
        precondition(model.preview?.text == Fixture.send)
        let shown = model.preview!.text
        model.createDossier()
        precondition(model.stage == .running(.dossier))
        await settle(model)

        // Exactly the bytes shown were sent, with search, to the chosen model.
        let sent = world.google.started("dossier")
        precondition(sent.count == 1)
        precondition(sent[0].body["input"] as? String == shown, "The preview is what was sent")
        precondition(sent[0].body["model"] as? String == GeminiClient.model)
        let folder = world.run.appendingPathComponent("cloud")
        let record = try String(
            contentsOf: folder.appendingPathComponent("sent/send.txt"), encoding: .utf8)
        precondition(record == shown)
        let told = try JSONSerialization.jsonObject(
            with: Data(contentsOf: folder.appendingPathComponent("sent/choices.json")))
        precondition(told as? [String: String] == ["today": "2026-12-17"], "Only the day")
        precondition(
            !FileManager.default.fileExists(atPath: folder.appendingPathComponent("preview").path))
        precondition(
            world.google.requests.contains { $0.method == "DELETE" }, "Google's copy deleted")

        // The dossier and its notes.
        precondition(model.stage == .dossier, "\(model.stage)")
        let dossier = model.dossier!
        precondition(dossier.text == Fixture.dossier)
        precondition(dossier.sources.map(\.url) == ["https://example.org/lisbon"], "Only web links")
        precondition(dossier.suggestions == [Fixture.suggestion])
        // A possible child's name Gemini found; their family name was sent with an adult's.
        let hidden = dossier.notes.hidden
        precondition(hidden.filter { !$0.alsoNamed }.map(\.word) == ["Pim"], "\(hidden)")
        precondition(hidden.contains { $0.alsoNamed && $0.word == "Brack" }, "\(hidden)")
        precondition(dossier.notes.clues.keys.sorted() == ["S002"], "\(dossier.notes.clues)")
        precondition(dossier.notes.invented.isEmpty && dossier.notes.altered.isEmpty)
        precondition(model.legend?.explain("P-12") == "Pim Brack")
        precondition(model.legend?.explain("BANK-01")?.hasPrefix("PT50") == true)
        precondition(model.legend?.explain("S001")?.hasPrefix("Rua das Flores building") == true)
        precondition(model.legend?.explain("P-99") == nil)
        let notes = folder.appendingPathComponent("dossier.notes.json")
        let modes = (permissions(notes), permissions(folder))
        precondition(modes == (0o600, 0o700), "Private files")
        // Never a second dossier over this one, nor its record of what was sent replaced.
        await model.build()
        model.createDossier()
        precondition(world.google.started("dossier").count == 1 && model.preview != nil)

        // Statements: no search, the child's name taken out, one request for replacements.
        model.writeStatements()
        await settle(model)
        let asked = world.google.started("statements")
        precondition(asked.count == 1 && asked[0].body["tools"] == nil, "No search for the quiz")
        let input = asked[0].body["input"] as! String
        precondition(input.hasPrefix(Fixture.statementsPrompt))
        precondition(input.contains("\nEVIDENCE\n" + Fixture.pack))
        precondition(!input.contains("Pim") && input.contains("P-12 is named"))
        precondition(
            input.hasSuffix(
                "END OF FILE\nNow write all 110 statements, following every rule above."),
            "The task again after the long evidence")
        let again = world.google.started("replacements")
        precondition(again.count == 1, "Replacements are asked for once")
        let more = again[0].body["input"] as! String
        precondition(more.contains("Write exactly 8 new statements"), "96 passed; 4 spare")
        precondition(!more.contains("Now write all 110"), "Only the replacements' own task")
        precondition(!more.contains("probably prefer tea"), "Failed ones are not sent back")
        precondition(!more.contains("Pim"), "A child's name is never sent back")
        let quiz = model.quiz!
        precondition(quiz.statements.count == 100 && quiz.dropped == 0, "\(quiz.statements.count)")
        precondition(!quiz.statements.contains { $0.text.contains("Pim") })
        precondition(model.stage == .quiz(answered: 0, of: 100))

        // Answers are saved at once and picked up by a later launch.
        for i in 0..<7 { model.answer(i, i == 3 ? .unsure : (i == 5 ? .no : .yes)) }
        let later = world.model()
        later.prepare(run: world.run, offered: true)
        precondition(later.quiz?.answered == 7 && later.quiz?.resumePage == 1)
        precondition(later.stage == .quiz(answered: 7, of: 100))
        precondition(later.dossier?.text == Fixture.dossier, "The dossier is read back too")
        for i in 7..<100 { later.answer(i, i % 10 == 0 ? .no : .yes) }
        precondition(later.stage == .scored)
        let score = later.quiz!
        precondition(score.count(.yes) == 89 && score.count(.no) == 10 && score.count(.unsure) == 1)
        let types = Dictionary(uniqueKeysWithValues: score.breakdown(\.type))
        precondition(types.values.reduce(0) { $0 + $1.values.reduce(0, +) } == 100)
        precondition(
            later.legend?.fill("P-12 and BANK-01 at S001")
                == "Pim Brack and PT50 0002 0123 1234 5678 9015 4 at Rua das Flores building")

        // Create again deletes the dossier and the quiz at once; nothing is reused.
        precondition(later.createAgain())
        precondition(later.stage == .ready && later.dossier == nil && later.quiz == nil)
        let next = world.model()
        next.prepare(run: world.run, offered: true)
        precondition(next.stage == .ready, "Nothing old comes back: \(next.stage)")
        await next.build()
        next.createDossier()
        await settle(next)
        precondition(world.google.started("dossier").count == 2 && next.stage == .dossier)
        // Delete removes everything, with what earlier versions kept.
        try Data("{}".utf8).write(to: folder.appendingPathComponent("setup.json"))
        await next.build()
        precondition(next.deleteDossier())
        precondition(next.stage == .ready && next.legend == nil && next.preview == nil)
        let left = try FileManager.default.contentsOfDirectory(atPath: folder.path)
        precondition(left == [RunLock.file], "\(left.sorted())")
    }

    /// 110 asked for, 2 failing: the first 100 that pass make the quiz, with no second request.
    @MainActor static func spareStatements() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.firstCount = 110
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        model.writeStatements()
        await settle(model)
        precondition(world.google.started("replacements").isEmpty, "No second request")
        let quiz = model.quiz!
        precondition(quiz.statements.count == 100 && quiz.dropped == 0)
        precondition(
            quiz.statements.last?.text.contains("statement102") == true, "First 100 that pass")
    }

    /// Quitting while Google writes: the next launch picks up the same job, never a new one.
    @MainActor static func quitWhileWriting() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        var model: CloudModel? = try await ready(world)
        world.google.hold = true
        model!.createDossier()
        await until("the dossier job") { dossierRunning(world) }
        precondition(model!.stage == .running(.dossier))
        // Nothing is deleted while its job runs.
        precondition(!model!.createAgain() && !model!.deleteDossier())
        precondition(
            FileManager.default.fileExists(
                atPath: world.run.appendingPathComponent("cloud/sent/send.txt").path))
        // The app quits: nothing is cancelled at Google, and the run lock is let go.
        await model!.detach()
        precondition(!world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(world.jobs.current(run: world.run, kind: .dossier)?.state == .running)
        model = nil
        let relaunched = world.model()
        world.google.hold = false
        relaunched.prepare(run: world.run, offered: true)
        await settle(relaunched)
        precondition(relaunched.stage == .dossier, "\(relaunched.stage)")
        precondition(world.google.started("dossier").count == 1, "Not paid for twice")
        precondition(
            world.jobs.all().filter { $0.kind == .dossier && !$0.replaced }.count == 1,
            "One job, picked up again")
    }

    /// Stop cancels and deletes at Google; sending again needs the owner's yes.
    @MainActor static func stopAndPayAgain() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        world.google.hold = true
        model.createDossier()
        await until("the dossier job") { dossierRunning(world) }
        model.stop()
        await settle(model)
        precondition(world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(
            model.notice?.contains("Stopped") == true, "\(String(describing: model.notice))")
        world.google.hold = false
        await model.build()
        model.createDossier()
        await settle(model)
        precondition(model.payAgain != nil, "A stopped job is not paid for again unasked")
        precondition(world.google.started("dossier").count == 1)
        model.answerPayAgain(model.payAgain!, false)
        precondition(world.google.started("dossier").count == 1)
        await model.build()
        model.createDossier()
        await settle(model)
        // The answer counts even once the alert has cleared the question.
        let question = model.payAgain!
        model.payAgain = nil
        model.answerPayAgain(question, true)
        await settle(model)
        precondition(world.google.started("dossier").count == 2 && model.stage == .dossier)
        // Stop deleted the first answers, so Google Maps was asked again.
        precondition(world.google.started("building").count == 4)
        precondition(
            world.google.deletedJobs.isSuperset(of: ["job1", "job2", "job3"]),
            "Stop deleted the dossier and the answers it continued: \(world.google.deletedJobs)")
    }

    /// A model with the key and the text to send ready.
    @MainActor static func ready(_ world: FlowWorld, run: URL? = nil) async throws -> CloudModel {
        try world.keys.save(Fixture.key)
        let model = world.model()
        model.prepare(run: run ?? world.run, offered: true)
        await model.build()
        return model
    }

    static func dossierRunning(_ world: FlowWorld) -> Bool {
        world.jobs.current(run: world.run, kind: .dossier)?.state == .running
    }
    static func naming(_ world: FlowWorld) -> Bool {
        world.jobs.current(run: world.run, kind: .building, spot: "S001")?.state == .running
    }

    /// Google Maps names each home's and workplace's building first, one request after
    /// another in one conversation, and the dossier continues it; the dossier's own text is
    /// unchanged. Google's copies are deleted once the dossier is saved.
    @MainActor static func buildingsFirst() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        precondition(model.preview?.buildings.map(\.spot) == ["S001", "S004"])
        let shown = model.preview!.text
        model.createDossier()
        await settle(model)
        let asked = world.google.started("building")
        precondition(asked.count == 2, "\(asked.count)")
        let tools = asked[0].body["tools"] as! [[String: Any]]
        precondition(
            tools.count == 1 && tools[0]["type"] as? String == "google_maps"
                && tools[0]["latitude"] as? Double == 38.71234
                && tools[0]["longitude"] as? Double == -9.13901, "Maps around that place only")
        precondition(asked[0].body["previous_interaction_id"] == nil)
        precondition(asked[1].body["previous_interaction_id"] as? String == "job1", "One chain")
        let dossier = world.google.started("dossier")
        precondition(dossier.count == 1)
        precondition(dossier[0].body["previous_interaction_id"] as? String == "job2")
        precondition(dossier[0].body["input"] as? String == shown, "Nothing added to the text")
        let dossierTools = (dossier[0].body["tools"] as! [[String: Any]]).map {
            $0["type"] as! String
        }
        precondition(!dossierTools.contains("google_maps"), "Google refuses Maps with Search")
        precondition(world.google.deletedJobs.isSuperset(of: ["job1", "job2", "job3"]))
        let kept = world.jobs.all().filter { $0.kind == .building }
        precondition(kept.count == 2 && kept.allSatisfy { $0.keep == nil && $0.deletedAtGoogle })
        let result = model.dossier!
        precondition(result.buildings.map(\.spot) == ["S001", "S004"])
        precondition(
            result.buildings[0].shown
                == "S001 Tower, Rua das Flores, Baixa, Lisbon (high: the only block at the point; runner-up: Casa Azul)",
            result.buildings[0].shown)
        // An answer saved before runner-ups were asked for.
        let older = CloudDossier.Building(
            spot: "S001", text: "S001 | S001 Tower | Rua das Flores | Baixa | Lisbon | high | why",
            sources: [])
        precondition(older.shown == "S001 Tower, Rua das Flores, Baixa, Lisbon (high: why)", older.shown)
        precondition(
            result.buildings[0].sources.map(\.url) == ["https://maps.google.com/maps?cid=101"],
            "Only web links")
        let alone = world.jobs.current(run: world.run, kind: .dossier)!.cost!
        precondition(result.cost! > alone + 1, "The cost includes the Google Maps requests")
    }

    @MainActor static func aPlaceThatFailsIsLeftOut() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.failSpots = ["S001"]
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        let asked = world.google.started("building")
        precondition(asked.count == 2 && asked[1].body["previous_interaction_id"] == nil)
        precondition(
            world.google.started("dossier")[0].body["previous_interaction_id"] as? String
                == "job2")
        precondition(model.stage == .dossier && model.dossier!.buildings.map(\.spot) == ["S004"])
        precondition(world.google.deletedJobs.contains("job1"), "The failed one is deleted")
    }

    /// Quitting while Google Maps answers: nothing is cancelled, and the next launch picks
    /// the same request up, asks about the rest, and sends the dossier.
    @MainActor static func quitWhileNaming() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdBuildings = true
        var model: CloudModel? = try await ready(world)
        model!.createDossier()
        await until("Google Maps") { naming(world) && model!.activity == .naming(done: 0, of: 2) }
        precondition(model!.stage == .running(.dossier))
        await model!.detach()
        precondition(!world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        let waiting = world.jobs.current(run: world.run, kind: .building, spot: "S001")!
        precondition(waiting.state == .running && waiting.keep == true)
        model = nil
        world.google.holdBuildings = false
        let relaunched = world.model()
        relaunched.prepare(run: world.run, offered: true)
        await settle(relaunched)
        precondition(relaunched.stage == .dossier, "\(relaunched.stage)")
        precondition(world.google.started("building").count == 2, "S001 is not asked twice")
        precondition(
            world.google.started("dossier").first?.body["previous_interaction_id"] as? String
                == "job2")
    }

    @MainActor static func stopWhileNaming() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdBuildings = true
        let model = try await ready(world)
        model.createDossier()
        await until("Google Maps") { naming(world) }
        model.stop()
        await settle(model)
        precondition(world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(world.google.started("dossier").isEmpty && model.dossier == nil)
        precondition(
            model.notice?.contains("Stopped") == true, "\(String(describing: model.notice))")
        precondition(world.jobs.all().allSatisfy { $0.keep == nil }, "Nothing left kept")
        precondition(world.google.deletedJobs.contains("job1"), "Google's copy is deleted")
    }

    /// Stop while a request is on its way: it is let through, then cancelled and deleted,
    /// so nothing is left that may have been charged, and the rest is never sent.
    @MainActor static func stopWhileStarting() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        world.google.holdStarts()
        model.createDossier()
        await until("a request on its way") { world.google.startsWaiting == 1 }
        precondition(
            world.jobs.current(run: world.run, kind: .building, spot: "S001")?.state == .starting)
        model.stop()
        world.google.releaseStarts()
        await settle(model)
        precondition(world.google.started("building").count == 1, "The rest never sent")
        precondition(world.google.started("dossier").isEmpty)
        precondition(world.google.deletedJobs.contains("job1"), "\(world.google.deletedJobs)")
        precondition(
            world.jobs.all().allSatisfy { $0.state != .starting }, "Nothing may have been charged")
        precondition(
            model.notice?.contains("Stopped") == true, "\(String(describing: model.notice))")
        await model.build()
        model.createDossier()
        await settle(model)
        precondition(model.payAgain == nil && model.stage == .dossier, "\(model.stage)")
    }

    /// The owner said to try again, then quit while Google Maps answered: the next launch
    /// goes on without asking again, and the dossier is sent once.
    @MainActor static func quitAfterTheOwnersYes() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        var model: CloudModel? = try await ready(world)
        world.google.hold = true
        model!.createDossier()
        await until("the dossier job") { dossierRunning(world) }
        model!.stop()
        await settle(model!)
        world.google.hold = false
        world.google.holdBuildings = true
        await model!.build()
        model!.createDossier()
        await settle(model!)
        precondition(model!.payAgain != nil)
        model!.answerPayAgain(model!.payAgain!, true)
        await until("Google Maps again") {
            naming(world) && model!.activity == .naming(done: 0, of: 2)
        }
        await model!.detach()
        model = nil
        world.google.holdBuildings = false
        let relaunched = world.model()
        relaunched.prepare(run: world.run, offered: true)
        await settle(relaunched)
        precondition(relaunched.payAgain == nil, "The owner's yes is kept")
        precondition(relaunched.stage == .dossier, "\(relaunched.stage)")
        precondition(world.google.started("dossier").count == 2)
        precondition(world.google.started("building").count == 4, "Nothing asked twice")
        let lost = world.jobs.all().filter { $0.kind == .building && $0.state == .running }
        precondition(lost.isEmpty, "\(lost)")
    }

    /// Another copy of the app is in the middle of the chain: this one leaves it alone, and
    /// the first copy finishes its dossier.
    @MainActor static func anotherCopyMidChain() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdBuildings = true
        let first = try await ready(world)
        first.createDossier()
        await until("Google Maps") { naming(world) && first.activity == .naming(done: 0, of: 2) }
        let second = world.model()
        second.prepare(run: world.run, offered: true)
        await settle(second)
        precondition(
            second.notice?.contains("Another copy") == true,
            "\(String(describing: second.notice))")
        precondition(
            !world.google.requests.contains { $0.method == "DELETE" },
            "The other copy's jobs are not deleted")
        world.google.holdBuildings = false
        await settle(first)
        precondition(first.stage == .dossier && first.dossier!.buildings.count == 2)
        precondition(world.google.started("building").count == 2)
    }

    /// Another copy of the app works on the run: setup's reading, Create again and Delete are
    /// refused, saying so, and nothing is deleted.
    @MainActor static func anotherCopyHoldsTheRun() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        var other: RunLock? = try RunLock(run: world.run)
        precondition(!model.createAgain() && !model.deleteDossier() && other != nil)
        let refused = CloudJobProblem.otherCopy.errorDescription
        precondition(model.notice == refused, "\(String(describing: model.notice))")
        let reply = world.run.appendingPathComponent("cloud/dossier.reply.json")
        precondition(model.dossier != nil && FileManager.default.fileExists(atPath: reply.path))
        precondition(world.jobs.all().allSatisfy { !$0.replaced }, "No job marked replaced")
        model.notice = nil
        await model.build()
        precondition(model.preview == nil && model.notice == refused, "Setup's reading too")
        other = nil
        precondition(model.createAgain() && model.dossier == nil)
    }

    /// The owner opens another run while the statements are written: nothing is written or
    /// sent for that run, and the quiz is made in its own run once it is opened again.
    @MainActor static func anotherRunOpenedMeanwhile() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(model.stage == .dossier)
        world.google.firstCount = 110
        world.google.hold = true
        model.writeStatements()
        await until("the statements job") {
            world.jobs.current(run: world.run, kind: .statements)?.state == .running
        }
        let other = try world.otherRun()
        model.prepare(run: other, offered: true)
        world.google.hold = false
        await until("the statements") { !model.busyElsewhere }
        let quiz = { (run: URL) in run.appendingPathComponent("cloud/quiz.json").path }
        precondition(!FileManager.default.fileExists(atPath: quiz(other)), "Not in the other")
        precondition(model.quiz == nil && model.activity == nil, "The other run shows nothing")
        model.prepare(run: world.run, offered: true)
        precondition(model.quiz?.statements.count == CloudChecks.wanted)
        precondition(FileManager.default.fileExists(atPath: quiz(world.run)))
        precondition(world.google.started("statements").count == 1)
    }

    /// One job at a time for all runs. A job another run left running at the last quit
    /// waits while this run's job runs, nothing is sent for it meanwhile, and it is picked
    /// up once the slot is free.
    @MainActor static func anotherRunWaitsItsTurn() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let other = try world.otherRun()
        world.google.hold = true
        var earlier: CloudModel? = try await ready(world, run: other)
        earlier!.createDossier()
        await until("the other run's dossier") {
            world.jobs.current(run: other, kind: .dossier)?.state == .running
        }
        await earlier!.detach()
        earlier = nil
        let model = try await ready(world)
        model.createDossier()
        await until("this run's dossier") { dossierRunning(world) }
        model.prepare(run: other, offered: true)
        precondition(!model.running && model.busyElsewhere && model.stage == .ready)
        await model.build()
        model.createDossier()
        precondition(world.google.started("dossier").count == 2, "Nothing sent meanwhile")
        world.google.hold = false
        await until("the other run's dossier, picked up") { model.dossier != nil }
        await settle(model)
        precondition(world.google.started("dossier").count == 2, "Picked up, not sent again")
        let first = world.run.appendingPathComponent("cloud/dossier.reply.json")
        precondition(FileManager.default.fileExists(atPath: first.path))
    }

    /// The dossier's reply is gone but its job is done: nothing is sent over it.
    @MainActor static func noDossierOverASavedOne() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let first = try await ready(world)
        first.createDossier()
        await settle(first)
        let folder = world.run.appendingPathComponent("cloud")
        try FileManager.default.removeItem(at: folder.appendingPathComponent("dossier.reply.json"))
        let sent = try Data(contentsOf: folder.appendingPathComponent("sent/send.txt"))
        let model = try await ready(world)
        precondition(model.dossier == nil && model.preview != nil)
        model.createDossier()
        precondition(world.google.started("dossier").count == 1 && model.preview != nil)
        let still = try Data(contentsOf: folder.appendingPathComponent("sent/send.txt"))
        precondition(still == sent, "What was sent is kept")
    }

    /// Forgetting the key says what only that key can still delete; a job already running
    /// goes on, and deletes its copies, with the key it was sent with.
    @MainActor static func forgettingTheKeyWarns() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        world.google.hold = true
        model.createDossier()
        await until("the dossier job") { dossierRunning(world) }
        model.forgetKey()
        precondition(
            model.notice?.contains("only that key can delete them") == true,
            "\(String(describing: model.notice))")
        world.google.hold = false
        await settle(model)
        precondition(model.dossier != nil && !model.keySaved)
        precondition(
            world.google.deletedJobs.isSuperset(of: ["job1", "job2", "job3"]),
            "Deleted with the job's own key: \(world.google.deletedJobs)")
    }

    @MainActor static func blockedDossier() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.blockDossier = true
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(model.blocked && model.dossier == nil && model.stage == .ready)
        precondition(model.notice?.contains("safety filter") == true)
    }

    /// The file the engine reads: the day, and nothing else.
    static func choicesFile() throws {
        let noon = ISO8601DateFormatter().date(from: "2026-12-17T12:00:00Z")!
        let file = try JSONSerialization.jsonObject(with: CloudModel.choicesFile(today: noon))
        precondition(file as? [String: String] == ["today": "2026-12-17"], "\(file)")
    }

    static func statementParsing() {
        precondition(
            CloudModel.toAskFor(missing: 2) == 6 && CloudModel.toAskFor(missing: 100) == 110)
        let none = CloudModel.replacementsInput("BASE", kept: [])
        precondition(
            none.contains("ALREADY WRITTEN AND CHECKED\n(none)") && none.contains("exactly 110 new")
        )
        let rows = try! CloudModel.statements(
            #"{"statements":[{"text":" One. ","topic":"habit"},{"text":""},{"why":"x"}]}"#)
        precondition(rows.count == 1 && rows[0].text == "One." && rows[0].people.isEmpty)
        precondition((try? CloudModel.statements("not json")) == nil)
        let hits = [
            CloudChecks.HiddenName(line: 2, who: "P-12", word: "Pim", alsoNamed: false),
            CloudChecks.HiddenName(line: 1, who: "P-12", word: "Brack", alsoNamed: true),
        ]
        precondition(
            CloudModel.withoutHiddenNames("Pim Brack\nPim and pim, Pimm Brack", hits)
                == "Pim Brack\nP-12 and P-12, Pimm Brack")
        precondition(CloudModel.safeLink("javascript:alert(1)") == nil)
        precondition(CloudModel.safeLink("file:///etc/hosts") == nil)
        precondition(CloudModel.safeLink("https://example.org/a")?.host == "example.org")
    }

}
