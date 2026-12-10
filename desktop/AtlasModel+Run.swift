import AppKit
import Darwin
import Foundation
import UniformTypeIdentifiers

extension AtlasModel {
    func restoreRecentPilot() async {
        defer { restoringRun = false }
        guard let path = runController.recentWorkspace else { return }
        let run = URL(fileURLWithPath: path)
        guard FileManager.default.fileExists(atPath: run.appendingPathComponent("atlas.json").path)
        else { return }
        workspace = run
        await refresh()
        if pipelineResumable && runController.activeWorkspace == path {
            runFreshPilot()
        }
    }
    func choosePilot(sample: Int = 1) {
        guard !working else { return }
        if waitForModel({ [weak self] in self?.choosePilot(sample: sample) }) { return }
        if waitForAnalysisAssets({ [weak self] in self?.choosePilot(sample: sample) }) { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.zip]
        panel.allowsMultipleSelection = true
        panel.message = "Select all the ZIP parts of your Google Photos export."
        panel.prompt = "Start run"
        guard panel.runModal() == .OK else { return }
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[
            0
        ].appendingPathComponent("LibraryAtlas/Runs")
        workspace = base.appendingPathComponent(UUID().uuidString)
        people = []
        excluded = []
        percent = sample
        hasFreshPipeline = true
        pipelineResumable = true
        pilotPhase = .import
        runFreshPilot(archives: panel.urls)
    }
    /// Reuse the app's selected source paths without modifying the previous run.
    func startFreshPilot(from previous: URL, at destination: URL, percent requested: Int) {
        guard !working else { return }
        if waitForModel({ [weak self] in
            self?.startFreshPilot(from: previous, at: destination, percent: requested)
        }) {
            return
        }
        if waitForAnalysisAssets({ [weak self] in
            self?.startFreshPilot(from: previous, at: destination, percent: requested)
        }) {
            return
        }
        guard (1...100).contains(requested),
            previous.standardizedFileURL != destination.standardizedFileURL
        else {
            error = "Choose a new workspace and a sample percentage from 1 to 100."
            return
        }
        busy = true
        error = nil
        Task {
            do {
                let data = try await client.call(workspace: previous, arguments: ["pilot-status"])
                let status = try JSONSerialization.jsonObject(with: data) as? [String: Any]
                guard let plan = status?["plan"] as? [String: Any],
                    let state = RunState(rawValue: plan["state"] as? String ?? ""),
                    [.complete, .completeWithGaps, .completeWithErrors].contains(state),
                    let paths = plan["archives"] as? [String], !paths.isEmpty
                else {
                    throw NSError(
                        domain: "Atlas", code: 1,
                        userInfo: [
                            NSLocalizedDescriptionKey:
                                "The previous run must finish before starting a fresh sample."
                        ])
                }
                // Failing if the destination already exists makes repeated launch requests safe.
                try FileManager.default.createDirectory(
                    at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
                guard Darwin.mkdir(destination.path, 0o700) == 0 else {
                    throw NSError(
                        domain: "Atlas", code: 1,
                        userInfo: [
                            NSLocalizedDescriptionKey:
                                "The new workspace already exists or cannot be created. Existing results were preserved."
                        ])
                }
                workspace = destination
                percent = requested
                people = []
                excluded = []
                hasFreshPipeline = true
                pipelineResumable = true
                pilotPhase = .import
                busy = false
                runFreshPilot(archives: paths.map { URL(fileURLWithPath: $0) })
            } catch {
                busy = false
                self.error = error.localizedDescription
            }
        }
    }
    func refreshPipelineStatus() async {
        guard let source = workspace else { return }
        await refreshPublicationStatus()
        let request = pilotStatusRequests.begin()
        let value: PipelineStatus
        do {
            let data = try await call(["pilot-status"])
            value = try decoder.decode(PipelineStatus.self, from: data)
            if value.available && value.plan == nil {
                throw DecodingError.dataCorrupted(
                    .init(
                        codingPath: [], debugDescription: "An available run has no saved plan"))
            }
        } catch {
            guard workspace == source, pilotStatusRequests.accepts(request),
                !Task.isCancelled, !isShuttingDown, !(error is CancellationError)
            else { return }
            if let failure = error as? EngineFailure {
                switch failure.termination {
                case .cancelled, .shutdown: return
                default: break
                }
            }
            let message =
                error is DecodingError
                ? "The saved run status is incompatible or malformed. Saved work is preserved."
                : "Could not read the saved run status: \(error.localizedDescription)"
            pipelineStatusError = message
            self.error = message
            return
        }
        guard workspace == source, pilotStatusRequests.accepts(request),
            !Task.isCancelled, !isShuttingDown
        else { return }
        if error == pipelineStatusError { error = nil }
        pipelineStatusError = nil
        hasFreshPipeline = value.available
        reviewLockedByPreview = value.identityReviewReady == false
        guard hasFreshPipeline, let plan = value.plan else {
            pipelineResumable = false
            return
        }
        pipelineResumable = value.resumable == true
        let state = plan.state
        let stage = plan.stage
        let savedPercent = plan.percent
        if savedPercent.isFinite, (1...100).contains(savedPercent),
            savedPercent.rounded() == savedPercent
        {
            percent = Int(savedPercent)
        }
        let enteringFeedback = pilotState != .awaitingFaceReview && state == .awaitingFaceReview
        runVersion = plan.version
        pilotState = state
        if enteringFeedback && hasCombinedFeedback { showingFaceFeedback = true }
        if pilotPhase != stage { pilotPhaseFraction = 0 }
        pilotPhase = stage
        completedPilotPhases = Set(plan.completed)
        overallETA = value.remainingEstimateSeconds
        etaKind = value.remainingEstimateKind
        etaBasis = value.estimateBasis
    }
    func updatePilotProgress(_ activity: String, fraction: Double) {
        let phases: Set<PipelineStage>
        switch activity {
        case "inventory": phases = [.import]
        case "native discovery": phases = [.scoutBootstrap, .scoutFinal]
        case "Previewing photos before face review", "Analyzing preview photos": phases = [.preview]
        case "visual": phases = [.observe]
        case "Connected profile documents":
            phases = [.earlyDocuments, .mainDocuments, .documents]
        case "reconciliation", "dossier_comparison":
            phases = [.reconcile]
        default: return
        }
        guard let phase = pilotPhase, phases.contains(phase) else { return }
        pilotPhaseFraction = max(pilotPhaseFraction, min(1, fraction))
    }
    @discardableResult func finishFaceReview() -> Bool {
        guard canFinishFaceReview else { return false }
        runFreshPilot(finishReview: true)
        return true
    }
    func runFreshPilot(archives: [URL] = [], finishReview: Bool = false) {
        guard !working, let workspace else { return }
        guard archives.isEmpty || analysisAssets.ready else {
            error = "Library Atlas is still preparing. Please try again when it is ready."
            return
        }
        if waitForModel({ [weak self] in
            guard self?.workspace == workspace else { return }
            self?.runFreshPilot(archives: archives, finishReview: finishReview)
        }) {
            return
        }
        guard let modelDirectory else { return }
        runController.begin(workspace)
        if !archives.isEmpty {
            reviewLockedByPreview = true
            runVersion = "atlas-feedback-dossier-4"
        }
        busy = true
        analysisActive = true
        cancelled = false
        error = nil
        runTask = Task {
            let poll = pollAnalysis()
            defer {
                poll.cancel()
                analysisActive = false
                busy = false
                runTask = nil
            }
            do {
                var restarts = 0
                while true {
                    do {
                        let flags =
                            finishReview
                            ? [
                                hasCombinedFeedback
                                    ? "--finish-identity-review" : "--finish-face-review"
                            ] : []
                        let assetFlags =
                            archives.isEmpty
                            ? []
                            : ["--analysis-assets", analysisAssets.root.path]
                        _ = try await call(
                            [
                                "run-pilot", "--native-worker", native.path, "--inference-worker",
                                inference.path, "--model", modelDirectory.path, "--percent",
                                String(percent),
                            ] + flags + assetFlags + archives.map(\.path))
                        break
                    } catch {
                        await refreshPipelineStatus()
                        guard
                            runController.shouldRetry(
                                error, resumable: pipelineResumable, attempts: restarts)
                        else { throw error }
                        restarts += 1
                        try await Task.sleep(for: .seconds(1))
                    }
                }
                if !isShuttingDown { runController.finish() }
                await refresh()
            } catch {
                let message = error.localizedDescription
                await refreshPipelineStatus()
                if !isShuttingDown { runController.finish() }
                if !cancelled {
                    self.error = message
                }
            }
        }
    }
    func resumePilot() { runFreshPilot() }
    func pollAnalysis() -> Task<Void, Never> {
        Task {
            while analysisActive && !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(15)) } catch { return }
                if analysisActive && !reviewBusy {
                    await refreshPipelineStatus()
                    if !hasFreshPipeline && faceReviewPending {
                        do { try await refreshPeople() } catch {
                            self.error = error.localizedDescription
                        }
                    }
                }
            }
        }
    }
    func stop() {
        guard !isShuttingDown else { return }
        pendingModelAction = nil
        pendingAssetAction = nil
        cancelled = true
        if runController.activeWorkspace == workspace?.path {
            runController.finish()
        }
        client.cancel()
    }
}
