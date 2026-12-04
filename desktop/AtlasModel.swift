import AppKit
import Foundation
import SwiftUI

@MainActor final class AtlasModel: ObservableObject {
    let faceReview = FaceReviewState()
    @Published var showingConnectedProfile = false
    @Published var showingFaceFeedback = false
    @Published var workspace: URL? {
        didSet {
            guard workspace != oldValue else { return }
            if error == pipelineStatusError { error = nil }
            pipelineStatusError = nil
            overallETA = nil
            hasFreshPipeline = false
            pipelineResumable = false
            pilotState = nil
            pilotPhase = nil
            completedPilotPhases = []
            pilotPhaseFraction = 0
            reviewLockedByPreview = false
            personToEdit = nil
            reviewNotice = ""
            pendingIgnores.removeAll()
            optimisticIgnores.removeAll()
            savingIgnores = false
            faceReview.recentPerson = nil
        }
    }
    @Published var people: [Person] = [] {
        didSet {
            faceReview.people = people
        }
    }
    @Published var reviewNotice = ""
    @Published var busy = false { didSet { syncReviewAvailability() } }
    @Published var analysisActive = false { didSet { syncReviewAvailability() } }
    @Published var reviewBusy = false { didSet { syncReviewAvailability() } }
    @Published var refreshing = false
    @Published var savingIgnores = false { didSet { faceReview.savingIgnores = savingIgnores } }
    var pendingIgnores: [Person] = []
    var optimisticIgnores = Set<String>()
    @Published private(set) var isShuttingDown = false
    var working: Bool { busy || reviewBusy || refreshing || savingIgnores || isShuttingDown }
    var canFinishFaceReview: Bool {
        pilotState == .awaitingFaceReview && !working && personToEdit == nil
            && modelDirectory != nil
    }
    var runTask: Task<Void, Never>?
    var pendingModelAction: (() -> Void)?
    var canReview: Bool { !reviewBusy && (!busy || analysisActive) }
    @Published var faceReviewPending = false { didSet { syncReviewAvailability() } }
    @Published var reviewLockedByPreview = false { didSet { syncReviewAvailability() } }
    var canReviewPeople: Bool { canReview && !faceReviewPending && !reviewLockedByPreview }
    @Published var overallETA: Double?
    @Published var error: String? {
        didSet { if faceReview.error != error { faceReview.error = error } }
    }
    @Published var percent = 1
    @Published var personToEdit: Person?
    var preselectedMergeGroups: Set<String> = []
    @Published var excluded = Set<String>()
    @Published var modelDirectory: URL?
    @Published var pilotState: RunState?
    @Published var pilotPhase: PipelineStage?
    @Published var pilotPhaseFraction = 0.0
    @Published var completedPilotPhases: Set<PipelineStage> = []
    @Published var restoringRun = false

    var pilotFinished: Bool { pilotState?.isFinished == true }
    var publishedReport: URL? {
        guard pilotFinished, completedPilotPhases.contains(.export),
            let url = workspace?.appendingPathComponent("connected-profile.md")
        else { return nil }
        return url
    }
    @Published var hasFreshPipeline = false
    @Published var pipelineResumable = false
    func syncReviewAvailability() {
        if faceReview.busy != reviewBusy { faceReview.busy = reviewBusy }
        if faceReview.allowed != canReviewPeople { faceReview.allowed = canReviewPeople }
    }
    var peopleRequests = ReviewRequestGate()
    var pilotStatusRequests = ReviewRequestGate()
    var pipelineStatusError: String?
    var cancelled: Bool {
        get { runController.cancelled }
        set {
            runController.cancelled = newValue
            if !newValue { client.resetCancellation() }
        }
    }
    func shutdown() async {
        isShuttingDown = true
        runController.cancelled = true
        pendingModelAction = nil
        modelSetup.pause()
        await modelSetup.wait()
        let running = runTask
        await client.shutdown()
        await running?.value
    }

    let client: any EngineCalling
    let runController: RunController
    let resources: EngineResources
    let modelSetup: ModelSetup
    var inference: URL { resources.inferenceWorker }
    var native: URL { resources.nativeWorker }
    var decoder: JSONDecoder {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }

    init(
        resources: URL = Bundle.main.resourceURL!, loadArguments: Bool = true,
        pilotDefaults: UserDefaults = .standard, launchArguments: [String] = CommandLine.arguments,
        client: (any EngineCalling)? = nil, modelSetup: ModelSetup? = nil
    ) {
        self.resources = EngineResources(root: resources)
        self.client = client ?? EngineClient(resources: self.resources)
        self.runController = RunController(defaults: pilotDefaults)
        self.modelSetup = modelSetup ?? ModelSetup(resources: self.resources)
        modelDirectory = self.modelSetup.directory
        self.modelSetup.onReady = { [weak self] directory in
            guard let self, !self.isShuttingDown else { return }
            self.modelDirectory = directory
            let action = self.pendingModelAction
            self.pendingModelAction = nil
            action?()
        }
        guard loadArguments else { return }
        self.modelSetup.check()
        if let at = launchArguments.firstIndex(of: "--start-pilot-from") {
            guard launchArguments.count > at + 1,
                let target = launchArguments.firstIndex(of: "--workspace"),
                launchArguments.count > target + 1,
                let sample = launchArguments.firstIndex(of: "--pilot-percent"),
                launchArguments.count > sample + 1,
                let requested = Int(launchArguments[sample + 1]), (1...100).contains(requested)
            else {
                error =
                    "A fresh run needs a completed source workspace, a new workspace and a sample percentage from 1 to 100."
                return
            }
            startFreshPilot(
                from: URL(fileURLWithPath: launchArguments[at + 1]),
                at: URL(fileURLWithPath: launchArguments[target + 1]), percent: requested)
            return
        }
        if let index = launchArguments.firstIndex(of: "--workspace"),
            launchArguments.count > index + 1
        {
            workspace = URL(fileURLWithPath: launchArguments[index + 1])
            restoringRun = true
            Task {
                await refresh()
                restoringRun = false
                if launchArguments.contains("--refine-people") {
                    do {
                        _ = try await call(["feedback", "auto_group", "--json", "{}"])
                        try await refreshPeople()
                        reviewNotice = "Automatic matches grouped. You can undo this change."
                    } catch { self.error = error.localizedDescription }
                }
                if launchArguments.contains("--resume-pilot") {
                    resumePilot()
                } else if launchArguments.contains("--discover-context") {
                    discoverContext()
                }
                if launchArguments.contains("--show-connected-profile") {
                    showingConnectedProfile = true
                }
                if launchArguments.contains("--show-face-feedback")
                    && pilotState == .awaitingFaceReview
                {
                    showingFaceFeedback = true
                }
            }
        } else if launchArguments.contains("--start-pilot") {
            Task {
                try? await Task.sleep(for: .milliseconds(400))
                choosePilot()
            }
        } else {
            restoringRun = true
            Task { await restoreRecentPilot() }
        }
    }

    /// Keep the requested run action pending while setup is completed, without blocking report reads.
    func waitForModel(_ action: @escaping () -> Void) -> Bool {
        if let issue = modelSetup.requirementError {
            error = issue
            return true
        }
        guard modelDirectory == nil else { return false }
        pendingModelAction = action
        return true
    }
}
