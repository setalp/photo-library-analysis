import Foundation

// Steps 4 to 6 against a made-up run, a fake engine and a fake Google: what the finish
// screen offers, the key, setup, the exact text sent, the dossier and its notes, the
// statements with one request for replacements, the quiz, and starting again.

@main struct CheckCloudFlow {
    @MainActor static func main() async throws {
        try await offeredOnlyWithAnOwner()
        try await wholeFlow()
        try await spareStatements()
        try await noStatementsAskAgain()
        try await quitWhileWriting()
        try await quitWhileWritingTheQuiz()
        try await stoppingTheQuizKeepsTheDossier()
        try await theQuizFollowsOnceTheRunIsShown()
        try await laterStepsWaitForTheKey()
        try await theOwnersYesWaitsForTheKey()
        try await theKeyIsAskedForOnlyWhenNeeded()
        try await aQuizNeverSentIsStillWanted()
        try await theKeyIsNeverSaved()
        try await failedDossierPaysAgainOnlyWithYes()
        try await failedResearchWaitsForYes()
        try await blockedDossier()
        try await buildingsFirst()
        try await peopleResearchedNext()
        try await peopleNotFound()
        try await onlyPeopleFoundAreLookedAtTwice()
        try await aFailedSecondLookKeepsTheFirst()
        try await theOwnersAnswerStartsEveryOther()
        try await anOwnerFoundLaterPaysForNobodyAgain()
        try await quitWhileResearching()
        try await aPlaceThatFailsIsLeftOut()
        try await quitWhileNaming()
        try await noStopWhileNaming()
        try await lostStartIsNotCarriedOn()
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
        let malformed = await model.useKey("not a key")
        precondition(!malformed)
        precondition(world.google.requests.isEmpty, "A malformed key is never sent")
        let wrong = await model.useKey("wrong-key-0123456789abcdef")
        precondition(!wrong)
        precondition(model.notice != nil, "A wrong key is explained")
        precondition(!model.hasKey, "A refused key is not kept")
        let right = await model.useKey("  \(Fixture.key)\n")
        precondition(right)
        precondition(model.stage == .ready && model.hasKey)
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
        world.google.holdStatements = true
        model.createDossier()
        precondition(model.stage == .running(.dossier))
        await until("the statements job") {
            world.jobs.current(run: world.run, kind: .statements)?.state == .running
        }
        // The same click writes the quiz: the owner still sees one job going on, which, unlike
        // the dossier, can be stopped.
        precondition(model.stage == .running(.statements) && model.stoppable)
        precondition(!model.createAgain() && !model.deleteDossier(), "Not while it is written")
        world.google.holdStatements = false
        await settle(model)

        // Exactly the bytes shown were sent, with search, to the chosen model.
        let sent = world.google.started("dossier")
        precondition(sent.count == 1)
        // After Google Maps' answers, as earlier turns of the conversation.
        precondition(turns(sent[0]).last?.text == shown, "The preview is what was sent")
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
        precondition(model.stage == .quiz(answered: 0, of: 100), "\(model.stage)")
        let dossier = model.dossier!
        precondition(dossier.text == Fixture.dossier)
        precondition(dossier.sources.map(\.url) == ["https://example.org/lisbon"], "Only web links")
        precondition(dossier.suggestions == [Fixture.suggestion])
        precondition(dossier.notes.invented.isEmpty && dossier.notes.altered.isEmpty)
        precondition(model.legend?.explain("Corvane Vantoskey") == "Corvane Vantoskey")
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

        // Statements: no search, the dossier as it came back, one request for replacements.
        let asked = world.google.started("statements")
        precondition(asked.count == 1 && asked[0].body["tools"] == nil, "No search for the quiz")
        let input = asked[0].body["input"] as! String
        precondition(input.hasPrefix(Fixture.statementsPrompt))
        precondition(input.contains("\nEVIDENCE\n" + Fixture.pack))
        precondition(input.contains("\n\nFILE\n" + Fixture.dossier), "The dossier unchanged")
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
        precondition(!more.contains("on 3 March"), "Failed ones are not sent back")
        let quiz = model.quiz!
        precondition(quiz.statements.count == 100 && quiz.dropped == 0, "\(quiz.statements.count)")
        precondition(model.stage == .quiz(answered: 0, of: 100))

        // Answers are saved at once and picked up by a later launch.
        for i in 0..<7 { model.answer(i, i == 3 ? .unsure : (i == 5 ? .no : .yes)) }
        let later = world.model()
        later.prepare(run: world.run, offered: true)
        precondition(later.quiz?.answered == 7 && later.quiz?.resumePage == 1)
        precondition(later.stage == .quiz(answered: 7, of: 100))
        precondition(!later.hasKey && later.keyReason == nil, "The quiz needs no key")
        precondition(later.dossier?.text == Fixture.dossier, "The dossier is read back too")
        for i in 7..<100 { later.answer(i, i % 10 == 0 ? .no : .yes) }
        precondition(later.stage == .scored)
        let score = later.quiz!
        precondition(score.count(.yes) == 89 && score.count(.no) == 10 && score.count(.unsure) == 1)
        let types = Dictionary(uniqueKeysWithValues: score.breakdown(\.type))
        precondition(types.values.reduce(0) { $0 + $1.values.reduce(0, +) } == 100)
        precondition(
            later.legend?.fill("BANK-01 at S001")
                == "PT50 0002 0123 1234 5678 9015 4 at Rua das Flores building")

        // Create again deletes the dossier and the quiz at once; nothing is reused.
        precondition(later.createAgain())
        precondition(later.stage == .needsKey && later.dossier == nil && later.quiz == nil)
        let next = world.model()
        next.prepare(run: world.run, offered: true)
        precondition(next.stage == .needsKey, "Nothing old comes back: \(next.stage)")
        await next.useKey(Fixture.key)
        precondition(next.stage == .ready)
        await next.build()
        next.createDossier()
        await settle(next)
        precondition(world.google.started("dossier").count == 2)
        precondition(next.stage == .quiz(answered: 0, of: 100), "\(next.stage)")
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
        precondition(world.google.started("replacements").isEmpty, "No second request")
        let quiz = model.quiz!
        precondition(quiz.statements.count == 100 && quiz.dropped == 0)
        precondition(
            quiz.statements.last?.text.contains("statement102") == true, "First 100 that pass")
    }

    /// Both replies empty: no quiz of nothing is kept, and Write the quiz asks Gemini
    /// afresh, only when the owner says so.
    @MainActor static func noStatementsAskAgain() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.emptyStatements = true
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(model.quiz == nil && model.stage == .dossier, "\(model.stage)")
        precondition(model.notice?.contains("no statements") == true, "\(model.notice ?? "")")
        precondition(world.google.started("replacements").count == 1, "Asked once")
        precondition(world.jobs.current(run: world.run, kind: .statements) == nil)
        world.google.emptyStatements = false
        model.writeStatements()
        await settle(model)
        precondition(world.google.started("statements").count == 2, "Asked afresh")
        precondition(model.quiz?.statements.count == CloudChecks.wanted)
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
        try await enterKeyAgain(relaunched, world)
        precondition(relaunched.stage == .quiz(answered: 0, of: 100), "\(relaunched.stage)")
        precondition(world.google.started("dossier").count == 1, "Not paid for twice")
        precondition(
            world.jobs.all().filter { $0.kind == .dossier && !$0.replaced }.count == 1,
            "One job, picked up again")
    }

    /// No Stop once the pack is sent; a dossier that failed is sent again only with the
    /// owner's yes.
    @MainActor static func failedDossierPaysAgainOnlyWithYes() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        world.google.hold = true
        world.google.failDossier = true
        model.createDossier()
        await until("the dossier job") { dossierRunning(world) }
        precondition(!model.stoppable, "No Stop once the pack is sent")
        model.stop()
        world.google.hold = false
        await settle(model)
        precondition(!world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(model.payAgain != nil, "A failed job is not paid for again unasked")
        precondition(world.google.started("dossier").count == 1)
        model.answerPayAgain(model.payAgain!, false)
        precondition(world.google.started("dossier").count == 1)
        world.google.failDossier = false
        await model.build()
        model.createDossier()
        await settle(model)
        // The answer counts even once the alert has cleared the question.
        let question = model.payAgain!
        model.payAgain = nil
        model.answerPayAgain(question, true)
        await settle(model)
        precondition(world.google.started("dossier").count == 2 && model.stage == .quiz(answered: 0, of: 100))
        // The answers saved on the first try are reused: Google Maps is not asked again.
        precondition(world.google.started("building").count == 2)
        precondition(turns(world.google.started("dossier")[1]).count == 5)
        precondition(
            world.google.deletedJobs.isSuperset(of: ["job1", "job2", "job3"]),
            "Each answer and the failed dossier were deleted: \(world.google.deletedJobs)")
    }

    /// A person whose research failed is left out, and asked about again only with the
    /// owner's yes to pay for another try of the dossier.
    @MainActor static func failedResearchWaitsForYes() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = FakeCloudEngine.people
        world.google.failSpots = ["R02"]
        world.google.failDossier = true
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(world.google.started("research").count == 2)
        // The two places and R01, each a question and its answer, then the pack.
        let first = turns(world.google.started("dossier")[0])
        precondition(first.count == 7, "\(first.count)")
        world.google.failSpots = []
        world.google.failDossier = false
        await model.build()
        model.createDossier()
        await settle(model)
        let question = model.payAgain!
        precondition(question.message.contains("research request that failed"), question.message)
        precondition(world.google.started("research").count == 2, "Nothing paid for unasked")
        model.answerPayAgain(question, true)
        await settle(model)
        // R01's saved answer is reused; only R02, which failed, is asked again.
        precondition(world.google.started("research").count == 3 && model.stage == .quiz(answered: 0, of: 100))
        precondition(turns(world.google.started("dossier")[1]).count == 9)
    }

    /// A launch after a quit has no key: it says what waits for it and sends Google nothing,
    /// however often the run's status is read, until the key is entered.
    @MainActor static func enterKeyAgain(_ model: CloudModel, _ world: FlowWorld) async throws {
        let before = world.google.requests.count
        for _ in 0..<3 { model.prepare(run: world.run, offered: true) }
        try await Task.sleep(for: .milliseconds(30))
        precondition(!model.running && !model.hasKey && model.stage == .needsKey)
        // Sent already, or still to be sent after the research it waits for.
        let what = dossierRunning(world) ? "pick up your dossier" : "go on with your dossier"
        precondition(
            model.keyReason?.contains(what) == true,
            "\(String(describing: model.keyReason))")
        precondition(world.google.requests.count == before, "Nothing goes to Google without it")
        await model.useKey(Fixture.key)
        precondition(model.keyReason == nil && model.running, "Picked up once it is entered")
        await settle(model)
    }

    /// Write the quiz after a relaunch asks for the key, then goes on by itself. A wrong
    /// key leaves it waiting.
    @MainActor static func laterStepsWaitForTheKey() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.emptyStatements = true
        let first = try await ready(world)
        first.createDossier()
        await settle(first)
        world.google.emptyStatements = false
        world.google.firstCount = 110
        let model = world.model()
        model.prepare(run: world.run, offered: true)
        precondition(model.stage == .dossier && model.keyReason == nil)
        model.writeStatements()
        precondition(!model.running && model.keyReason?.contains("go on with your quiz") == true)
        let wrong = await model.useKey("wrong-key-0123456789abcdef")
        precondition(!wrong && model.keyReason != nil && model.activity == nil)
        precondition(world.google.started("statements").count == 1, "Only the first try")
        await model.useKey(Fixture.key)
        await settle(model)
        precondition(model.quiz != nil && world.google.started("statements").count == 2)
    }

    /// Stop ends only the quiz: the dossier is kept, and nothing is sent again unasked, by this
    /// launch or a later one.
    @MainActor static func stoppingTheQuizKeepsTheDossier() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdStatements = true
        let model = try await ready(world)
        model.createDossier()
        await until("the statements job") {
            world.jobs.current(run: world.run, kind: .statements)?.state == .running
        }
        model.stop()
        await settle(model)
        precondition(model.stage == .dossier && model.dossier != nil && model.quiz == nil)
        model.prepare(run: world.run, offered: true)
        let later = world.model()
        later.prepare(run: world.run, offered: true)
        precondition(later.stage == .dossier && later.keyReason == nil)
        await later.useKey(Fixture.key)
        await settle(later)
        precondition(!model.running && later.stage == .dossier)
        precondition(world.google.started("statements").count == 1)
    }

    /// Quitting while the quiz is written: the next launch picks up the same request.
    @MainActor static func quitWhileWritingTheQuiz() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdStatements = true
        let model = try await ready(world)
        model.createDossier()
        await until("the statements job") {
            world.jobs.current(run: world.run, kind: .statements)?.state == .running
        }
        await model.detach()
        world.google.holdStatements = false
        let later = world.model()
        later.prepare(run: world.run, offered: true)
        precondition(later.keyReason?.contains("pick up your quiz") == true)
        await later.useKey(Fixture.key)
        await settle(later)
        precondition(later.stage == .quiz(answered: 0, of: 100))
        precondition(world.google.started("statements").count == 1, "Not paid for twice")
    }

    /// Another run is on screen when the dossier comes back: its quiz is written, without
    /// another click, once the run is shown again, even by a later launch.
    @MainActor static func theQuizFollowsOnceTheRunIsShown() async throws {
        for relaunch in [false, true] {
            let world = FlowWorld()
            defer { world.remove() }
            world.google.hold = true
            var model = try await ready(world)
            model.createDossier()
            await until("the dossier job") { dossierRunning(world) }
            model.prepare(run: try world.otherRun(), offered: true)
            world.google.hold = false
            await until("the dossier") { !model.busyElsewhere }
            precondition(world.google.started("statements").isEmpty)
            if relaunch {
                await model.detach()
                model = world.model()
            }
            model.prepare(run: world.run, offered: true)
            if relaunch {
                precondition(model.keyReason?.contains("go on with your quiz") == true)
                await model.useKey(Fixture.key)
            }
            await settle(model)
            precondition(model.stage == .quiz(answered: 0, of: 100), "\(model.stage)")
            precondition(world.google.started("dossier").count == 1)
            precondition(world.google.started("statements").count == 1)
        }
    }

    /// The owner's yes to paying again, given after the key was forgotten, is kept until a key
    /// is entered.
    @MainActor static func theOwnersYesWaitsForTheKey() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.failDossier = true
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        world.google.failDossier = false
        model.forgetKey()
        model.answerPayAgain(model.payAgain!, true)
        precondition(!model.running && model.keyReason != nil)
        precondition(world.google.started("dossier").count == 1)
        await model.useKey(Fixture.key)
        await settle(model)
        precondition(model.stage == .quiz(answered: 0, of: 100) && world.google.started("dossier").count == 2)
    }

    /// A finished dossier opened later needs no key, but there is a field for one after Use
    /// another key, and while Google stores a copy only a key can delete.
    @MainActor static func theKeyIsAskedForOnlyWhenNeeded() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        await until("the last delete") { world.jobs.all().allSatisfy(\.deletedAtGoogle) }
        model.forgetKey()
        precondition(!model.hasKey && model.asksForKey, "Another key can be entered")
        await model.useKey(Fixture.key)
        precondition(model.hasKey && model.quiz != nil)

        let later = world.model()
        later.prepare(run: world.run, offered: true)
        precondition(!later.asksForKey && later.leftAtGoogle == 0, "Nothing needs a key")
        let job = world.jobs.current(run: world.run, kind: .dossier)!
        try world.jobs.update(job.ref) {
            $0.deletedAtGoogle = false
            $0.started = later.today()
        }
        later.prepare(run: world.run, offered: true)
        precondition(later.asksForKey && later.leftAtGoogle == 1)
        await later.useKey(Fixture.key)
        await until("the delete") { world.jobs.all().allSatisfy(\.deletedAtGoogle) }
        precondition(later.leftAtGoogle == 0)
    }

    /// The quiz could not be sent when the dossier came back: it still is, once, when it can
    /// be. A dossier from before one click made both never sends one unasked.
    @MainActor static func aQuizNeverSentIsStillWanted() async throws {
        for wanted in [true, false] {
            let world = FlowWorld()
            defer { world.remove() }
            let model = try await ready(world)
            model.createDossier()
            await settle(model)
            // As if the app had quit after the dossier, before the quiz was recorded.
            let cloud = world.run.appendingPathComponent("cloud")
            for name in ["quiz.json", "statements.reply.json", "replacements.reply.json"] {
                try FileManager.default.removeItem(at: cloud.appendingPathComponent(name))
            }
            try world.jobs.change { list in
                list.removeAll { [.statements, .replacements].contains($0.kind) }
            }
            if !wanted {
                try FileManager.default.removeItem(
                    at: cloud.appendingPathComponent("sent/quiz.wanted"))
            }
            let before = world.google.started("statements").count
            let later = world.model()
            later.prepare(run: world.run, offered: true)
            await later.useKey(Fixture.key)
            await settle(later)
            precondition(
                world.google.started("statements").count == before + (wanted ? 1 : 0))
            precondition((later.quiz != nil) == wanted)
        }
    }

    /// No file the app writes holds the key.
    @MainActor static func theKeyIsNeverSaved() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.firstCount = 110
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(model.quiz != nil)
        let files = FileManager.default.enumerator(at: world.root, includingPropertiesForKeys: nil)!
            .compactMap { $0 as? URL }.filter { !$0.hasDirectoryPath }
        precondition(files.count > 5, "\(files.count)")
        for file in files {
            let saved = try Data(contentsOf: file)
            precondition(
                saved.range(of: Data(Fixture.key.utf8)) == nil,
                "The key is in \(file.lastPathComponent)")
        }
    }

    /// A model with the key and the text to send ready.
    @MainActor static func ready(_ world: FlowWorld, run: URL? = nil) async throws -> CloudModel {
        let model = world.model()
        model.prepare(run: run ?? world.run, offered: true)
        await model.useKey(Fixture.key)
        await model.build()
        return model
    }

    static func dossierRunning(_ world: FlowWorld) -> Bool {
        world.jobs.current(run: world.run, kind: .dossier)?.state == .running
    }
    static func naming(_ world: FlowWorld) -> Bool {
        world.jobs.current(run: world.run, kind: .building, spot: "S001")?.state == .running
    }
    /// A dossier request's input as conversation turns: each one's type and text.
    static func turns(_ request: FakeCloudGoogle.Request) -> [(type: String, text: String)] {
        (request.body["input"] as? [[String: Any]] ?? []).map { turn in
            let parts = turn["content"] as? [[String: Any]] ?? []
            return (
                turn["type"] as? String ?? "",
                parts.compactMap { $0["text"] as? String }.joined()
            )
        }
    }

    /// Google Maps names each home's and workplace's building first, each in a request of its
    /// own, and the dossier gets the questions and answers as earlier turns of its
    /// conversation; the dossier's own text is unchanged. Google's copy of each answer is
    /// deleted once it is saved.
    @MainActor static func buildingsFirst() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        let model = try await ready(world)
        precondition(model.preview?.buildings.map(\.spot) == ["S001", "S004"])
        let shown = model.preview!.text
        let questions = model.preview!.buildings.map(\.input)
        model.createDossier()
        await settle(model)
        let asked = world.google.started("building")
        precondition(asked.count == 2, "\(asked.count)")
        let tools = asked[0].body["tools"] as! [[String: Any]]
        precondition(
            tools.count == 1 && tools[0]["type"] as? String == "google_maps"
                && tools[0]["latitude"] as? Double == 38.71234
                && tools[0]["longitude"] as? Double == -9.13901, "Maps around that place only")
        precondition(
            asked.allSatisfy { $0.body["previous_interaction_id"] == nil },
            "Each on its own, billed for nothing else")
        precondition(world.google.deletedJobs.isSuperset(of: ["job1", "job2"]))
        let dossier = world.google.started("dossier")
        precondition(dossier.count == 1)
        precondition(dossier[0].body["previous_interaction_id"] == nil)
        let history = turns(dossier[0])
        precondition(
            history.map(\.type) == [
                "user_input", "model_output", "user_input", "model_output", "user_input",
            ], "\(history.map(\.type))")
        precondition(history[0].text == questions[0], "S001's question")
        precondition(history[1].text.hasPrefix("S001 | S001 Tower"), history[1].text)
        precondition(history[2].text == questions[1], "S004's question")
        precondition(history[4].text == shown, "Nothing added to the text")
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
        precondition(
            older.shown == "S001 Tower, Rua das Flores, Baixa, Lisbon (high: why)", older.shown)
        precondition(
            result.buildings[0].sources.map(\.url) == ["https://maps.google.com/maps?cid=101"],
            "Only web links")
        let alone = world.jobs.current(run: world.run, kind: .dossier)!.cost!
        precondition(result.cost! > alone + 1, "The cost includes the Google Maps requests")
    }

    /// After Google Maps, each person the owner named is researched in a request of its own,
    /// a few at a time, and the dossier gets the questions and answers as earlier turns, in
    /// the engine's order whatever order they finished in; the dossier's own text is
    /// unchanged. Google's copy of each is deleted once saved, and the cost includes them.
    @MainActor static func peopleResearchedNext() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = FakeCloudEngine.people
        let model = try await ready(world)
        precondition(model.preview?.research.map(\.id) == ["R01", "R02"])
        let shown = model.preview!.text
        model.createDossier()
        await settle(model)
        let asked = world.google.started("research")
        precondition(asked.count == 2, "\(asked.count)")
        for request in asked {
            let tools = (request.body["tools"] as! [[String: Any]]).map { $0["type"] as! String }
            precondition(tools == ["google_search", "url_context"], "\(tools)")
            precondition(request.body["previous_interaction_id"] == nil, "Each on its own")
        }
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 9, "\(history.map(\.type))")
        precondition(history[4].text == "Research R01: Rina Ferreira, 2019-2024")
        precondition(history[5].text == "R01 | studied at Escola Lumen", history[5].text)
        precondition(history[6].text.hasPrefix("Research R02") && history[7].text.hasPrefix("R02"))
        precondition(history[8].text == shown, "Nothing added to the text")
        let kept = world.jobs.all().filter { $0.kind == .research }
        precondition(kept.count == 2 && kept.allSatisfy { $0.state == .done && $0.deletedAtGoogle })
        let alone = world.jobs.current(run: world.run, kind: .dossier)!.cost!
        let buildings = world.jobs.all().filter { $0.kind == .building }.compactMap(\.cost)
        let research = kept.compactMap(\.cost)
        precondition(
            abs(model.dossier!.cost! - (alone + buildings.reduce(0, +) + research.reduce(0, +)))
                < 0.000_001, "The cost includes the research")
    }

    /// The owner is researched first. Someone no page is about is passed on as not to be
    /// searched for again; the owner's own answer stays as it came.
    @MainActor static func peopleNotFound() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = [FakeCloudEngine.owner] + FakeCloudEngine.people
        world.google.noPageSpots = ["R00", "R02"]
        let model = try await ready(world)
        precondition(model.preview?.research.map(\.id) == ["R00", "R01", "R02"])
        model.createDossier()
        await settle(model)
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 11, "\(history.map(\.type))")
        precondition(history[4].text.hasPrefix("Research R00"), "The owner first")
        precondition(history[5].text == "- Match: no page fits.", history[5].text)
        precondition(history[7].text == "R01 | studied at Escola Lumen", history[7].text)
        precondition(
            history[9].text.hasPrefix("Match: no page fits.")
                && history[9].text.contains("Samuel Okafor: do not search for them again"),
            history[9].text)
    }

    /// Only someone a page was found about is looked at a second time, in the same
    /// conversation; the dossier gets that answer in place of the first, and the cost and
    /// Google's copies cover both.
    @MainActor static func onlyPeopleFoundAreLookedAtTwice() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = [FakeCloudEngine.owner] + FakeCloudEngine.peopleTwice
        world.google.noPageSpots = ["R02"]
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        let asked = world.google.started("research")
        precondition(asked.count == 4, "The owner once, R01 twice, R02 once: \(asked.count)")
        let second = asked.map(turns).filter { $0.last?.text.contains(" again: ") == true }
        precondition(second.count == 1, "\(second.count)")
        precondition(
            second[0].map(\.type) == [
                "user_input", "model_output", "user_input", "model_output", "user_input",
            ]
                && second[0].map(\.text) == [
                    "Research R00: Ada Quillfeather, 2019-2024", "R00 | studied at Escola Lumen",
                    "Research R01: Rina Ferreira, 2019-2024", "R01 | studied at Escola Lumen",
                    "Research R01 again: jobs",
                ], "\(second[0])")
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 11, "One question and answer each: \(history.count)")
        precondition(history[6].text == "Research R01: Rina Ferreira, 2019-2024")
        precondition(history[7].text == "R01-more | studied at Escola Lumen", history[7].text)
        precondition(history[9].text.hasPrefix("Match: no page fits."), history[9].text)
        let kept = world.jobs.all().filter { $0.kind == .research }
        precondition(kept.count == 4 && kept.allSatisfy { $0.state == .done && $0.deletedAtGoogle })
        let others = world.jobs.all().filter { [.building, .dossier].contains($0.kind) }
        let all = (kept + others).compactMap(\.cost).reduce(0, +)
        precondition(abs(model.dossier!.cost! - all) < 0.000_001, "The cost includes both looks")
    }

    /// A second look that fails leaves the first look's answer.
    @MainActor static func aFailedSecondLookKeepsTheFirst() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = FakeCloudEngine.peopleTwice
        world.google.failSpots = ["R01-more"]
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 9, "\(history.count)")
        precondition(history[5].text == "R01 | studied at Escola Lumen", history[5].text)
        precondition(history[7].text == "R02-more | studied at Escola Lumen", history[7].text)
    }

    /// The owner is researched alone first; everyone else's conversation then starts with that
    /// question and answer. When no page fits the owner, theirs start without it.
    @MainActor static func theOwnersAnswerStartsEveryOther() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = [FakeCloudEngine.owner] + FakeCloudEngine.people
        world.google.holdResearch = true
        let model = try await ready(world)
        model.createDossier()
        await until("the owner's request") { world.google.started("research").count == 1 }
        try await Task.sleep(for: .milliseconds(50))
        precondition(world.google.started("research").count == 1, "The others wait")
        world.google.holdResearch = false
        await settle(model)
        let asked = world.google.started("research").map(turns)
        precondition(asked.count == 3 && asked[0].isEmpty, "\(asked)")
        for request in asked.dropFirst() {
            precondition(request.count == 3, "\(request)")
            precondition(request[0].text == "Research R00: Ada Quillfeather, 2019-2024")
            precondition(request[1].text == "R00 | studied at Escola Lumen", request[1].text)
            precondition(request[2].text.hasPrefix("Research R0"), request[2].text)
        }
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 11, "The owner's answer once: \(history.count)")

        let unknown = FlowWorld()
        defer { unknown.remove() }
        unknown.engine.research = world.engine.research
        unknown.google.noPageSpots = ["R00"]
        let other = try await ready(unknown)
        other.createDossier()
        await settle(other)
        precondition(
            unknown.google.started("research").allSatisfy { turns($0).isEmpty },
            "An owner no page fits tells the others nothing")
    }

    /// The owner's request fails and the others go without it. When it works on a later try,
    /// their saved answers are kept: nobody is paid for twice.
    @MainActor static func anOwnerFoundLaterPaysForNobodyAgain() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = [FakeCloudEngine.owner] + FakeCloudEngine.peopleTwice
        world.google.failSpots = ["R00"]
        world.google.failDossier = true
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        precondition(world.google.started("research").count == 5)
        world.google.failSpots = []
        world.google.failDossier = false
        await model.build()
        model.createDossier()
        await settle(model)
        model.answerPayAgain(model.payAgain!, true)
        await settle(model)
        let asked = world.google.started("research")
        precondition(asked.count == 6, "Only the owner is asked again: \(asked.count)")
        let history = turns(world.google.started("dossier").last!)
        precondition(history.count == 11, "\(history.count)")
        precondition(history[7].text == "R01-more | studied at Escola Lumen", history[7].text)
    }

    /// Quitting while people are researched: nothing is cancelled, and the next launch picks
    /// the same requests up and sends the dossier with every answer.
    @MainActor static func quitWhileResearching() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.engine.research = FakeCloudEngine.people
        world.google.holdResearch = true
        var model: CloudModel? = try await ready(world)
        model!.createDossier()
        await until("research") {
            world.google.started("research").count == 2
                && model!.activity == .researching(done: 0, of: 2)
        }
        precondition(!model!.stoppable, "No Stop while people are researched")
        await model!.detach()
        precondition(!world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(
            world.jobs.all().filter { $0.kind == .research }.allSatisfy { $0.state == .running })
        model = nil
        world.google.holdResearch = false
        let relaunched = world.model()
        try await enterKeyAgain(relaunched, world)
        precondition(relaunched.stage == .quiz(answered: 0, of: 100), "\(relaunched.stage)")
        precondition(world.google.started("research").count == 2, "Nobody is asked about twice")
        precondition(turns(world.google.started("dossier")[0]).count == 9, "Every answer")
    }

    @MainActor static func aPlaceThatFailsIsLeftOut() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.failSpots = ["S001"]
        let model = try await ready(world)
        model.createDossier()
        await settle(model)
        let asked = world.google.started("building")
        precondition(asked.count == 2)
        let history = turns(world.google.started("dossier")[0])
        precondition(history.count == 3 && history[1].text.hasPrefix("S004"), "Only S004's answer")
        precondition(model.stage == .quiz(answered: 0, of: 100) && model.dossier!.buildings.map(\.spot) == ["S004"])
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
        precondition(waiting.state == .running && waiting.keep == nil)
        model = nil
        world.google.holdBuildings = false
        let relaunched = world.model()
        try await enterKeyAgain(relaunched, world)
        precondition(relaunched.stage == .quiz(answered: 0, of: 100), "\(relaunched.stage)")
        precondition(world.google.started("building").count == 2, "S001 is not asked twice")
        precondition(turns(world.google.started("dossier")[0]).count == 5, "Both answers")
    }

    /// No Stop while Google Maps names places either: the run goes on to the dossier.
    @MainActor static func noStopWhileNaming() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdBuildings = true
        let model = try await ready(world)
        model.createDossier()
        await until("Google Maps") { naming(world) }
        precondition(!model.stoppable && model.running)
        model.stop()
        world.google.holdBuildings = false
        await settle(model)
        precondition(!world.google.requests.contains { $0.path.hasSuffix("/cancel") })
        precondition(world.google.started("dossier").count == 1 && model.stage == .quiz(answered: 0, of: 100))
    }

    /// A research request whose start was lost is left out, and later showings of the run
    /// never send it, or the dossier, again unasked, whether the dossier came back or not.
    @MainActor static func lostStartIsNotCarriedOn() async throws {
        for dossierFails in [false, true] {
            let world = FlowWorld()
            defer { world.remove() }
            world.engine.research = FakeCloudEngine.people
            world.google.loseSpots = ["R02"]
            world.google.failDossier = dossierFails
            var model: CloudModel? = try await ready(world)
            model!.createDossier()
            await settle(model!)
            precondition(
                world.jobs.current(run: world.run, kind: .research, spot: "R02")?.state
                    == .starting)
            precondition(world.google.started("dossier").count == 1)
            await model!.detach()
            model = nil
            world.google.loseSpots = []
            world.google.failDossier = false
            let relaunched = world.model()
            relaunched.prepare(run: world.run, offered: true)
            precondition(relaunched.keyReason == nil, "Nothing waits for the key")
            await relaunched.useKey(Fixture.key)
            await settle(relaunched)
            precondition(world.google.started("dossier").count == 1, "Nothing sent unasked")
            precondition(world.google.started("research").count == 1)
            precondition(relaunched.stage == (dossierFails ? .ready : .quiz(answered: 0, of: 100)))
        }
    }

    /// The owner said to try again, then quit while Google Maps answered the place that
    /// failed the first time: the next launch goes on without asking again, asks nothing
    /// twice, and the dossier is sent once.
    @MainActor static func quitAfterTheOwnersYes() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.failSpots = ["S001"]
        world.google.failDossier = true
        var model: CloudModel? = try await ready(world)
        model!.createDossier()
        await settle(model!)
        world.google.failDossier = false
        world.google.failSpots = []
        world.google.holdBuildings = true
        precondition(model!.payAgain != nil)
        model!.answerPayAgain(model!.payAgain!, true)
        await until("Google Maps again") {
            naming(world) && model!.activity == .naming(done: 0, of: 2)
        }
        await model!.detach()
        model = nil
        world.google.holdBuildings = false
        let relaunched = world.model()
        try await enterKeyAgain(relaunched, world)
        precondition(relaunched.payAgain == nil, "The owner's yes is kept")
        precondition(relaunched.stage == .quiz(answered: 0, of: 100), "\(relaunched.stage)")
        precondition(world.google.started("dossier").count == 2)
        // S001 failed and is asked again once; S004's saved answer is reused.
        precondition(world.google.started("building").count == 3, "Nothing asked twice")
        precondition(turns(world.google.started("dossier")[1]).count == 5, "Both answers")
        let lost = world.jobs.all().filter { $0.kind == .building && $0.state == .running }
        precondition(lost.isEmpty, "\(lost)")
    }

    /// Another copy of the app is naming buildings before its dossier: this one leaves it
    /// alone, and the first copy finishes its dossier.
    @MainActor static func anotherCopyMidChain() async throws {
        let world = FlowWorld()
        defer { world.remove() }
        world.google.holdBuildings = true
        let first = try await ready(world)
        first.createDossier()
        await until("Google Maps") { naming(world) && first.activity == .naming(done: 0, of: 2) }
        let second = world.model()
        second.prepare(run: world.run, offered: true)
        await second.useKey(Fixture.key)
        await settle(second)
        precondition(
            second.notice?.contains("Another copy") == true,
            "\(String(describing: second.notice))")
        precondition(
            !world.google.requests.contains { $0.method == "DELETE" },
            "The other copy's jobs are not deleted")
        world.google.holdBuildings = false
        await settle(first)
        precondition(first.stage == .quiz(answered: 0, of: 100) && first.dossier!.buildings.count == 2)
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
        world.google.firstCount = 110
        world.google.holdStatements = true
        model.createDossier()
        await until("the statements job") {
            world.jobs.current(run: world.run, kind: .statements)?.state == .running
        }
        let other = try world.otherRun()
        model.prepare(run: other, offered: true)
        world.google.holdStatements = false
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
        precondition(model.dossier != nil && !model.hasKey)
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
        precondition(CloudModel.safeLink("javascript:alert(1)") == nil)
        precondition(CloudModel.safeLink("file:///etc/hosts") == nil)
        precondition(CloudModel.safeLink("https://example.org/a")?.host == "example.org")
    }

}
