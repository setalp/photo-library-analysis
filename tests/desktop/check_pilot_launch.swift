import AppKit
import CryptoKit
import Foundation

private actor InjectedEngine: EngineCalling {
    private var requests: [(URL, [String])] = []
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        requests.append((workspace, arguments))
        if arguments == ["pilot-status"] {
            return Data(#"{"available":true,"plan":{"state":"awaiting_face_review","stage":"face_review","percent":2,"completed":["import","preview"]}}"#.utf8)
        }
        precondition(arguments == ["published-profile"])
        return Data(##"{"publication_id":"revision-one","reader_file":"connected-reader-one.md","reader":"# Revision one\n","people":[],"relationships":[],"places":[],"phases":[],"occasions":[],"interests":[]}"##.utf8)
    }
    func checkedRequests(in workspace: URL) -> Bool {
        requests.count == 2 && requests.allSatisfy { $0.0.path == workspace.path }
    }
}

private actor LifecycleEngine: EngineCalling {
    let fails: Bool
    var running = false
    private var continuation: CheckedContinuation<Data, Error>?
    init(fails: Bool) { self.fails = fails }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {
        continuation?.resume(throwing: EngineFailure(command: "run-pilot", status: 143, termination: .shutdown, diagnostics: "", log: nil))
        continuation = nil
    }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        if arguments.first == "run-pilot" {
            if fails {
                throw EngineFailure(command: "run-pilot", status: 1, termination: .exit,
                    diagnostics: "Pinned workers/model changed; saved work is preserved", log: nil)
            }
            running = true
            return try await withCheckedThrowingContinuation { continuation = $0 }
        }
        return Data(#"{"available":true,"resumable":true,"plan":{"state":"interrupted","stage":"observe","percent":2,"completed":["import"]}}"#.utf8)
    }
}

private actor StatusEngine: EngineCalling {
    enum Reply: Sendable { case data(Data), failure(EngineFailure), hold }
    var reply: Reply = .data(Data())
    private var continuation: CheckedContinuation<Data, Error>?
    var waiting: Bool { continuation != nil }
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func set(_ reply: Reply) { self.reply = reply }
    func finish(_ reply: Reply) {
        guard let continuation else { preconditionFailure("No pending status request") }
        self.continuation = nil
        switch reply {
        case .data(let data): continuation.resume(returning: data)
        case .failure(let error): continuation.resume(throwing: error)
        case .hold: preconditionFailure("A held request must finish")
        }
    }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        precondition(arguments == ["pilot-status"])
        switch reply {
        case .data(let data): return data
        case .failure(let error): throw error
        case .hold: return try await withCheckedThrowingContinuation { continuation = $0 }
        }
    }
}

private actor PreparedRunEngine: EngineCalling {
    var starts = 0
    nonisolated func resetCancellation() {}
    nonisolated func cancel() {}
    func shutdown() async {}
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void) async throws -> Data {
        if arguments.first == "run-pilot" { starts += 1; return Data("{}".utf8) }
        precondition(arguments == ["pilot-status"])
        return Data((starts == 0
            ? #"{"available":true,"resumable":true,"plan":{"state":"interrupted","stage":"observe","percent":1,"completed":["import"]}}"#
            : #"{"available":true,"resumable":false,"plan":{"state":"complete","stage":"finished","percent":1,"completed":["export"]}}"#).utf8)
    }
}

@main struct CheckPilotLaunch {
    @MainActor static func syntheticSetup() -> ModelSetup {
        // Mock engines do not load a model or require the host's inference hardware.
        ModelSetup(installer: nil, requirementError: nil)
    }

    @MainActor static func checkDeferredResume(in root: URL) async throws {
        let run = root.appendingPathComponent("deferred-run")
        try FileManager.default.createDirectory(at: run, withIntermediateDirectories: true)
        try Data("{}".utf8).write(to: run.appendingPathComponent("atlas.json"))
        let payload = Data("{}".utf8)
        let manifest = try ModelManifest(data: JSONSerialization.data(withJSONObject: [
            "repository": "fixture/model", "revision": String(repeating: "b", count: 40),
            "files": ["config.json": ["bytes": payload.count,
                "sha256": SHA256.hash(data: payload).map { String(format: "%02x", $0) }.joined()]]]))
        let installer = ModelInstaller(manifest: manifest, root: root.appendingPathComponent("deferred-model"))
        try FileManager.default.createDirectory(at: installer.directory, withIntermediateDirectories: true)
        try payload.write(to: installer.directory.appendingPathComponent("config.json"))
        let setup = ModelSetup(installer: installer, requirementError: nil)
        let suite = "LibraryAtlas.deferred.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        defaults.set(run.path, forKey: "LibraryAtlas.recentReviewedPilot")
        defaults.set(run.path, forKey: "LibraryAtlas.activeReviewedPilot")
        let client = PreparedRunEngine()
        let model = AtlasModel(resources: root, loadArguments: false, pilotDefaults: defaults,
                               client: client, modelSetup: setup)
        await model.restoreRecentPilot()
        let before = await client.starts
        precondition(before == 0 && model.pendingModelAction != nil && !model.busy && model.modelDirectory == nil,
                     "Restore started analysis before model verification")
        setup.check()
        await setup.wait()
        try await waitForIdle(model)
        let after = await client.starts
        precondition(after == 1 && model.publishedReport != nil && model.pendingModelAction == nil,
                     "A verified model did not resume the saved run")
    }
    @MainActor static func checkInjectedClient(in folder: URL) async throws {
        let client = InjectedEngine()
        let workspace = folder.appendingPathComponent("in-memory-workspace")
        let model = AtlasModel(resources: folder, loadArguments: false, client: client)
        model.workspace = workspace
        await model.refreshPipelineStatus()
        precondition(model.pilotState == .awaitingFaceReview && model.pilotPhase == .faceReview)
        precondition(model.completedPilotPhases == [.import, .preview] && model.percent == 2)
        let snapshot = try await PublishedReportSnapshot.load(beside: workspace.appendingPathComponent("connected-profile.md"), client: client)
        precondition(snapshot.profile.people.isEmpty && snapshot.profile.publicationID == "revision-one")
        precondition(snapshot.profile.records.isEmpty)
        precondition(snapshot.summary.location.lastPathComponent == "connected-reader-one.md")
        precondition(snapshot.summary.lines.first?.text == "Revision one")
        // No reader/alias file exists: the verified DB reader alone drives the window.
        let repeated = try snapshot.page(at: snapshot.summary.location)
        precondition(repeated.lines.first?.text == "Revision one")
        let alias = workspace.appendingPathComponent("connected-profile.md")
        let rebased = snapshot.localPage(alias)
        precondition(rebased?.lastPathComponent == "connected-reader-one.md")
        let checked = await client.checkedRequests(in: workspace)
        precondition(checked, "Run state and report loading bypassed the injected client")
    }

    @MainActor static func checkStatusFailures(in root: URL) async throws {
        let client = StatusEngine()
        let model = AtlasModel(resources: root, loadArguments: false, client: client)
        model.workspace = root
        let valid = Data(#"{"available":true,"resumable":true,"plan":{"state":"interrupted","stage":"observe","percent":2,"completed":["import"]}}"#.utf8)
        let invalid = Data(#"{"available":true,"resumable":true,"plan":{"state":"interrupted","stage":"unknown_phase","percent":2,"completed":[]}}"#.utf8)
        let failed = EngineFailure(command: "pilot-status", status: 1, termination: .exit,
                                   diagnostics: "Synthetic status read failure", log: nil)
        await client.set(.data(invalid))
        await model.refreshPipelineStatus()
        precondition(model.error?.contains("incompatible or malformed") == true)
        await client.set(.data(valid))
        await model.refreshPipelineStatus()
        precondition(model.error == nil && model.pipelineResumable && model.pilotPhase == .observe)
        await client.set(.failure(failed))
        await model.refreshPipelineStatus()
        precondition(model.error?.contains("Synthetic status read failure") == true)
        precondition(model.hasFreshPipeline && model.pipelineResumable && model.pilotPhase == .observe,
                     "Failed polling erased the last known valid run")
        await client.set(.data(invalid))
        await model.refreshPipelineStatus()
        precondition(model.error?.contains("incompatible or malformed") == true && model.percent == 2)
        await client.set(.data(valid))
        await model.refreshPipelineStatus()
        precondition(model.error == nil)
        model.error = "Unrelated save failure"
        await model.refreshPipelineStatus()
        precondition(model.error == "Unrelated save failure", "Status recovery cleared another action's error")
        model.error = nil
        await client.set(.failure(EngineFailure(command: "pilot-status", status: 143,
                         termination: .cancelled, diagnostics: "", log: nil)))
        await model.refreshPipelineStatus()
        precondition(model.error == nil && model.pilotPhase == .observe)

        func waitForRead() async throws {
            let deadline = Date().addingTimeInterval(5)
            while !(await client.waiting) {
                precondition(Date() < deadline, "Status request never started")
                try await Task.sleep(for: .milliseconds(10))
            }
        }
        await client.set(.hold)
        let stale = Task { await model.refreshPipelineStatus() }
        try await waitForRead()
        await client.set(.data(valid))
        await model.refreshPipelineStatus()
        await client.finish(.failure(failed))
        await stale.value
        precondition(model.error == nil, "A stale status failure replaced the newer successful result")

        await client.set(.hold)
        let cancelled = Task { await model.refreshPipelineStatus() }
        try await waitForRead()
        cancelled.cancel()
        await client.finish(.failure(failed))
        await cancelled.value
        precondition(model.error == nil, "A cancelled status read became a user-visible failure")

        await client.set(.hold)
        let previousWorkspace = Task { await model.refreshPipelineStatus() }
        try await waitForRead()
        model.workspace = root.appendingPathComponent("another-run")
        await client.finish(.data(valid))
        await previousWorkspace.value
        precondition(!model.hasFreshPipeline && model.pilotPhase == nil && model.error == nil,
                     "A previous workspace's status replaced the current workspace")
    }

    static func checkRecordProjection() throws {
        let finding: [String: Any] = ["id":"birth-date", "title":"Birth date", "label":"", "period":"Document states 1 February 1980", "status":"source-stated", "featured":true, "body":["Date of birth: 1 February 1980", "[Source](connected-sources-fixture.md#source-test)"], "people":[], "days":0]
        var payload: [String: Any] = ["publication_id":"fixture", "reader_file":"connected-profile-fixture.md", "reader":"", "people":[["id":"A", "name":"Avery", "owner":true, "findings":[]], ["id":"B", "name":"Blair", "owner":false, "findings":[]]], "relationships":[], "places":[], "phases":[], "occasions":[], "interests":[]]
        func decode() throws -> PublishedProfile {
            try JSONDecoder().decode(PublishedProfile.self, from: JSONSerialization.data(withJSONObject: payload))
        }
        let legacy = try decode()
        precondition(legacy.records.isEmpty, "Older publications without records must still load")
        payload["records"] = [finding]
        var relationship = finding
        relationship["id"] = "pair"; relationship["people"] = ["A", "B"]; relationship["days"] = 3
        payload["relationships"] = [relationship]
        let profile = try decode()
        precondition(profile.records.count == 1 && profile.records[0].body[0].contains("1 February 1980"))
        precondition(profile.records[0].period.contains("1 February 1980"))
        precondition(profile.records[0].body[1].contains("#source-test"))
        precondition(profile.graph.nodes.map(\.name) == ["Avery", "Blair"])
        precondition(profile.graph.edges.count == 1 && profile.graph.edges[0].photos == 3,
                     "Graph must use the published relationship's support")
    }

    @MainActor static func checkLifecycle(in root: URL) async throws {
        let suite = "LibraryAtlas.lifecycle.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let client = LifecycleEngine(fails: false)
        let model = AtlasModel(resources: root, loadArguments: false, pilotDefaults: defaults,
                               client: client, modelSetup: syntheticSetup())
        model.workspace = root; model.modelDirectory = root
        model.runFreshPilot()
        let deadline = Date().addingTimeInterval(10)
        while !(await client.running) {
            precondition(Date() < deadline, model.error ?? "The mock engine did not start")
            try await Task.sleep(for: .milliseconds(10))
        }
        await model.shutdown()
        precondition(!model.busy && !model.analysisActive && model.isShuttingDown)
        precondition(defaults.string(forKey: "LibraryAtlas.activeReviewedPilot") == root.path,
                     "Quitting discarded automatic resume intent")
        let failure = AtlasModel(resources: root, loadArguments: false, pilotDefaults: defaults,
                                 client: LifecycleEngine(fails: true), modelSetup: syntheticSetup())
        failure.workspace = root; failure.modelDirectory = root
        failure.runFreshPilot()
        try await waitForIdle(failure)
        precondition(failure.error?.contains("Pinned workers/model changed") == true)
        precondition(!failure.working && failure.hasFreshPipeline && !failure.pilotFinished)
        precondition(defaults.string(forKey: "LibraryAtlas.activeReviewedPilot") == nil,
                     "A nonrecovering failure retained automatic resume intent")
    }

    @MainActor static func checkUnsupportedHardware(in root: URL) async {
        let issue = AtlasHardware.issue(appleSilicon: true, memory: 7 * 1024 * 1024 * 1024, macOSMajor: 15)
        precondition(issue != nil)
        let client = LifecycleEngine(fails: false)
        let model = AtlasModel(resources: root, loadArguments: false, client: client,
                               modelSetup: ModelSetup(installer: nil, requirementError: issue))
        model.workspace = root; model.modelDirectory = root
        model.runFreshPilot()
        let running = await client.running
        precondition(!running && !model.busy && model.error == issue,
                     "An unsupported host started an inference run")
    }

    static func checkReportStructure(in folder: URL) throws {
        let summary = folder.appendingPathComponent("connected-profile.md")
        let complete = folder.appendingPathComponent("connected-complete-fixture.md")
        try """
        # Your connected profile
        ## People and relationships
        ### Possible household or family circle
        ## Life chapters and travel
        ### Return visits
        """.write(to: summary, atomically: true, encoding: .utf8)
        try """
        # Complete connected profile
        ## Shared travel
        Travel on seven dates. [Source](connected-sources-fixture.md#source-test)
        ## Return visits
        Repeated visits across multiple years.
        ## Possible household or family circle
        Found across recurring locations and travel.
        """.write(to: complete, atomically: true, encoding: .utf8)

        let overview = ReportDocument(location: summary, markdown: try String(contentsOf: summary, encoding: .utf8))
        precondition(overview.lines.filter { $0.level == 3 }.map(\.text) ==
                     ["Possible household or family circle", "Return visits"])
        let details = try ReportDocument(location: complete, summary: overview)
        precondition(details.lines.filter { $0.level > 1 }.map(\.text) ==
                     ["Report findings", "Possible household or family circle", "Return visits",
                      "Supporting evidence", "Shared travel"])
        let citation = details.lines.last!.markdown(relativeTo: complete).runs.compactMap(\.link).first
        precondition(citation?.lastPathComponent == "connected-sources-fixture.md")
        precondition(citation?.fragment == "source-test")
    }

    @MainActor static func waitForIdle(_ model:AtlasModel) async throws {
        let deadline=Date().addingTimeInterval(10)
        while model.busy {
            precondition(Date()<deadline,"Launch did not settle")
            try await Task.sleep(for:.milliseconds(20))
        }
    }
    @MainActor static func main() async throws {
        let root=FileManager.default.temporaryDirectory.appendingPathComponent("atlas-launch-\(UUID().uuidString)")
        defer {try? FileManager.default.removeItem(at:root)}
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try checkReportStructure(in: root)
        try checkRecordProjection()
        try await checkDeferredResume(in: root)
        try await checkStatusFailures(in: root)
        try await checkInjectedClient(in: root)
        try await checkLifecycle(in: root)
        await checkUnsupportedHardware(in: root)
        let engine=root.appendingPathComponent("Engine/library-atlas"),source=root.appendingPathComponent("source"),target=root.appendingPathComponent("target")
        try FileManager.default.createDirectory(at:engine.deletingLastPathComponent(),withIntermediateDirectories:true)
        try FileManager.default.createDirectory(at:source,withIntermediateDirectories:true)
        let script = #"""
#!/usr/bin/python3
import json,pathlib,sys,time
work=pathlib.Path(sys.argv[2]);command=sys.argv[3]
if command=='pilot-status':
 print((work/'status.json').read_text() if (work/'status.json').exists() else '{}')
elif command=='run-pilot':
 time.sleep(.15)
 if not (work/'atlas.json').exists():
  assert not list(work.iterdir()), 'Logger populated the fresh directory before the engine'
  (work/'atlas.json').write_text('{}')
 sys.stderr.write('{"stage":"fixture","completed":1,"total":1}\n');sys.stderr.flush()
 (work/'arguments.json').write_text(json.dumps(sys.argv[4:]))
 p=float(sys.argv[sys.argv.index('--percent')+1])
 (work/'connected-profile.md').write_text('# Your connected profile\n')
 result={'available':True,'plan':{'state':'complete','stage':'finished','percent':p,'completed':['export']}}
 (work/'status.json').write_text(json.dumps(result));print(json.dumps(result))
elif command=='people':print('[]')
else:print('{}')
"""#
        try script.write(to:engine,atomically:true,encoding:.utf8)
        try FileManager.default.setAttributes([.posixPermissions:0o755],ofItemAtPath:engine.path)
        func saveSource(_ state:String) throws {
            try JSONSerialization.data(withJSONObject:["available":true,"plan":["state":state,"percent":1,"archives":["/fictional/export part 1.zip","/fictional/export part 2.zip"]]]).write(to:source.appendingPathComponent("status.json"))
        }
        let suite="LibraryAtlas.fixture.\(UUID().uuidString)"
        let defaults=UserDefaults(suiteName:suite)!
        defer{defaults.removePersistentDomain(forName:suite)}
        try "{}".write(to: root.appendingPathComponent("config.json"), atomically: true, encoding: .utf8)
        let model=AtlasModel(resources:root,loadArguments:false,pilotDefaults:defaults,modelSetup:syntheticSetup())
        precondition(model.modelDirectory == nil, "An unverified model became available")
        model.modelDirectory = root // Synthetic engine fixtures do not load an inference model.
        try saveSource("running")
        model.startFreshPilot(from:source,at:target,percent:2)
        try await waitForIdle(model)
        precondition(!FileManager.default.fileExists(atPath:target.path),"Overlapping run was launched")
        precondition(model.error?.contains("must finish")==true)
        try saveSource("complete_with_errors")
        let original=try Data(contentsOf:source.appendingPathComponent("status.json"))
        model.startFreshPilot(from:source,at:target,percent:2)
        try await waitForIdle(model)
        let arguments=try JSONSerialization.jsonObject(with:Data(contentsOf:target.appendingPathComponent("arguments.json"))) as! [String]
        precondition(arguments[arguments.firstIndex(of:"--percent")!+1]=="2")
        precondition(Array(arguments.suffix(2))==["/fictional/export part 1.zip","/fictional/export part 2.zip"])
        precondition(model.percent==2)
        let logs=try FileManager.default.contentsOfDirectory(at:target,includingPropertiesForKeys:nil).filter{$0.pathExtension=="log"}
        precondition(logs.count==1,"Startup log was lost")
        let log=try String(contentsOf:logs[0],encoding:.utf8)
        precondition(log.contains("fixture"),"Startup stderr was not saved")
        let sourceAfter=try Data(contentsOf:source.appendingPathComponent("status.json"))
        precondition(sourceAfter==original,"Source run changed")
        let before=try Data(contentsOf:target.appendingPathComponent("arguments.json"))
        model.startFreshPilot(from:source,at:target,percent:2)
        try await waitForIdle(model)
        precondition(model.error?.contains("already exists")==true,"Duplicate launch was accepted")
        let targetAfter=try Data(contentsOf:target.appendingPathComponent("arguments.json"))
        precondition(targetAfter==before)
        model.percent=1
        await model.refresh()
        precondition(model.percent==2,"Saved percentage was not restored on reopening")
        func reviewStatus(_ ready:Bool,_ stage:String,_ state:String) async throws {
            let payload:[String:Any]=["available":true,"identity_review_ready":ready,"plan":["stage":stage,"state":state,"percent":2,"completed":[]]]
            try JSONSerialization.data(withJSONObject:payload).write(to:target.appendingPathComponent("status.json"))
            await model.refresh()
        }
        try await reviewStatus(false,"preview","interrupted")
        precondition(model.reviewLockedByPreview && !model.canReviewPeople,"Face edits opened before preview completion")
        try await reviewStatus(true,"face_review","awaiting_face_review")
        precondition(!model.reviewLockedByPreview && model.canReviewPeople,"Face edits did not open at the saved checkpoint")

        let reopened=AtlasModel(resources:root,loadArguments:false,pilotDefaults:defaults,modelSetup:syntheticSetup());reopened.modelDirectory=root
        await reopened.restoreRecentPilot()
        precondition(reopened.pilotState == .awaitingFaceReview && !reopened.busy,"Reopening must preserve the face-review checkpoint")

        let showReview = AtlasModel(resources: root, pilotDefaults: defaults, launchArguments:
            ["LibraryAtlas", "--workspace", target.path, "--show-face-feedback"], modelSetup: syntheticSetup())
        let reviewDeadline = Date().addingTimeInterval(10)
        while !showReview.showingFaceFeedback {
            precondition(Date() < reviewDeadline, "The saved face review did not open")
            try await Task.sleep(for: .milliseconds(20))
        }
        precondition(showReview.pilotState == .awaitingFaceReview && !showReview.busy)

        let fromLaunch=AtlasModel(resources:root,pilotDefaults:defaults,launchArguments:["LibraryAtlas","--workspace",target.path,"--finish-face-review"],modelSetup:syntheticSetup())
        fromLaunch.modelDirectory=root
        let limit=Date().addingTimeInterval(10)
        while fromLaunch.pilotState != .awaitingFaceReview {
            precondition(Date()<limit,"Launching with a deprecated argument should still wait for review")
            try await Task.sleep(for:.milliseconds(20))
        }
        try await Task.sleep(for:.milliseconds(300))
        precondition(!fromLaunch.busy && fromLaunch.pilotState == .awaitingFaceReview,"A launch argument advanced face review")
        let draft = Person(id: "draft", label: nil, owner: false, distinctAssets: 1, faces: [], differentFrom: [])
        fromLaunch.personToEdit = draft
        precondition(!fromLaunch.canFinishFaceReview && !fromLaunch.finishFaceReview(), "Completion discarded an open face editor")
        precondition(fromLaunch.personToEdit?.id == draft.id && !fromLaunch.busy)
        fromLaunch.personToEdit = nil // Explicit save/discard closes the editor.
        precondition(fromLaunch.canFinishFaceReview)
        fromLaunch.finishFaceReview()
        try await waitForIdle(fromLaunch)
        let confirmed=try JSONSerialization.jsonObject(with:Data(contentsOf:target.appendingPathComponent("arguments.json"))) as! [String]
        precondition(confirmed.contains("--finish-face-review"),"The explicit action should confirm review and advance")
        precondition(fromLaunch.publishedReport != nil && !fromLaunch.showingConnectedProfile,
                     "A completed run should offer its report without opening it automatically")

        let inFlight:[String:Any]=["available":true,"resumable":true,"plan":["stage":"observe","state":"running","percent":2,"completed":[]]]
        try JSONSerialization.data(withJSONObject:inFlight).write(to:target.appendingPathComponent("status.json"))
        defaults.set(target.path,forKey:"LibraryAtlas.activeReviewedPilot")
        await reopened.restoreRecentPilot()
        try await waitForIdle(reopened)
        precondition(reopened.publishedReport != nil && !reopened.showingConnectedProfile,
                     "Restoring a run should automatically finish and offer its report")
        let resumed=try JSONSerialization.jsonObject(with:Data(contentsOf:target.appendingPathComponent("arguments.json"))) as! [String]
        precondition(!resumed.contains("--review-faces") && !resumed.contains("--finish-face-review"))
        precondition(!resumed.contains(where:{$0.hasSuffix(".zip")}),"Restoring should reuse saved ZIP selection")
        precondition(defaults.string(forKey:"LibraryAtlas.activeReviewedPilot")==nil)
        print("Pilot launch checks passed, including saved face review and report availability after publication.")
    }
}
