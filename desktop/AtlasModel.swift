import AppKit
import Foundation
import SwiftUI

@MainActor final class AtlasModel: ObservableObject {
    let faceReview = FaceReviewState()
    let animalReview = AnimalReviewState()
    @Published var animalToEdit: AnimalReviewGroup?
    @Published var runVersion: String?
    @Published var etaKind: String?
    @Published var etaBasis: String?
    /// Image requests now run much slower than at the start of this run.
    @Published var machineSlowed = false
    /// Selected photos the run finished without analysing.
    @Published var unobservedPhotos = 0
    /// A battery or weak-charger notice for the run screen.
    @Published var powerNotice: String?
    var hasCombinedFeedback: Bool { runVersion == "atlas-feedback-dossier-4" }
    @Published var showingConnectedProfile = false
    @Published var showingFaceFeedback = false
    @Published var workspace: URL? {
        didSet {
            guard workspace != oldValue else { return }
            if error == pipelineStatusError { error = nil }
            pipelineStatusError = nil
            overallETA = nil
            etaKind = nil
            etaBasis = nil
            machineSlowed = false
            unobservedPhotos = 0
            powerNotice = nil
            runVersion = nil
            animalToEdit = nil
            preselectedAnimalMergeGroups = []
            animalRequests.invalidate()
            animalReview.clear()
            hasFreshPipeline = false
            pipelineResumable = false
            pipelineBlockedReason = nil
            pilotState = nil
            savedReport = nil
            pilotPhase = nil
            completedPilotPhases = []
            pilotPhaseFraction = 0
            pilotActivity = nil
            pilotRequestSeconds = nil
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
    var refreshQueued = false
    @Published var savingIgnores = false {
        didSet {
            faceReview.savingIgnores = savingIgnores
            syncReviewAvailability()
        }
    }
    var pendingIgnores: [Person] = []
    var optimisticIgnores = Set<String>()
    @Published private(set) var isShuttingDown = false
    var working: Bool { busy || reviewBusy || refreshing || savingIgnores || isShuttingDown }
    var canFinishFaceReview: Bool {
        pilotState == .awaitingFaceReview && !working && personToEdit == nil
            && animalToEdit == nil && (!hasCombinedFeedback || animalReview.ready)
            && !faceReviewPending && !reviewLockedByPreview && modelDirectory != nil
            && ownerChosen && pipelineBlockedReason == nil
    }
    /// The report is written about the one person marked “This is me”; the
    /// engine refuses Continue without exactly one, unless a completed face
    /// scan found no face at all. Hiding everyone is not the same thing.
    var ownerChosen: Bool {
        people.filter(\.owner).count == 1 || (noFacesFound && people.isEmpty)
    }
    /// Continue would make a report with no owner; the app asks first.
    var continuesWithoutOwner: Bool { noFacesFound && people.filter(\.owner).isEmpty }
    @Published var noFacesFound = false
    var runTask: Task<Void, Never>?
    var pendingModelAction: (() -> Void)?
    var pendingAssetAction: (() -> Void)?
    var canReview: Bool { !reviewBusy && (!busy || analysisActive) }
    @Published var faceReviewPending = false { didSet { syncReviewAvailability() } }
    @Published var reviewLockedByPreview = false { didSet { syncReviewAvailability() } }
    /// People and pets can be edited only while the run waits at the review;
    /// after Continue analysis they are final.
    var canReviewPeople: Bool {
        pilotState == .awaitingFaceReview && canReview && !faceReviewPending
            && !reviewLockedByPreview
    }
    @Published var overallETA: Double?
    @Published var error: String? {
        didSet { if faceReview.error != error { faceReview.error = error } }
    }
    @Published var percent = 1
    @Published var personToEdit: Person?
    var preselectedMergeGroups: Set<String> = []
    var preselectedAnimalMergeGroups: Set<String> = []
    @Published var excluded = Set<String>()
    @Published var modelDirectory: URL?
    @Published var pilotState: RunState? { didSet { syncReviewAvailability() } }
    @Published var pilotPhase: PipelineStage?
    @Published var pilotPhaseFraction = 0.0
    @Published var pilotActivity: String?
    @Published var pilotRequestSeconds: Int?
    @Published var completedPilotPhases: Set<PipelineStage> = []
    @Published var restoringRun = false

    var pilotFinished: Bool { pilotState?.isFinished == true }
    @Published var savedReport: URL?
    var publishedReport: URL? { savedReport }
    @Published var hasFreshPipeline = false
    @Published var pipelineResumable = false
    /// Why an unfinished run can never continue (for example it was started
    /// by another app version); the person starts a new run instead.
    @Published var pipelineBlockedReason: String?
    func syncReviewAvailability() {
        if faceReview.busy != reviewBusy { faceReview.busy = reviewBusy }
        if faceReview.allowed != canReviewPeople { faceReview.allowed = canReviewPeople }
        let animalsBusy = reviewBusy || savingIgnores
        if animalReview.busy != animalsBusy { animalReview.busy = animalsBusy }
        if animalReview.allowed != canReviewPeople { animalReview.allowed = canReviewPeople }
    }
    var peopleRequests = ReviewRequestGate()
    var animalRequests = ReviewRequestGate()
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
        pendingAssetAction = nil
        modelSetup.pause()
        analysisAssets.cancel()
        await modelSetup.wait()
        let running = runTask
        await client.shutdown()
        await analysisAssets.wait()
        await running?.value
    }

    let client: any EngineCalling
    let runController: RunController
    let resources: EngineResources
    let modelSetup: ModelSetup
    let analysisAssets: AnalysisAssetSetup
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
        client: (any EngineCalling)? = nil, modelSetup: ModelSetup? = nil,
        analysisAssets: AnalysisAssetSetup? = nil
    ) {
        self.resources = EngineResources(root: resources)
        self.client = client ?? EngineClient(resources: self.resources)
        self.analysisAssets =
            analysisAssets
            ?? AnalysisAssetSetup(
                client: self.client, seeds: self.resources.analysisAssetSeeds)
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
        self.analysisAssets.onReady = { [weak self] in
            guard let self, !self.isShuttingDown else { return }
            let action = self.pendingAssetAction
            self.pendingAssetAction = nil
            action?()
        }
        guard loadArguments else { return }
        self.modelSetup.download()
        self.analysisAssets.check()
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
                }
                if launchArguments.contains("--show-connected-profile") {
                    showingConnectedProfile = true
                }
                if launchArguments.contains("--show-face-feedback")
                    && pilotState == .awaitingFaceReview && pipelineBlockedReason == nil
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

    func waitForAnalysisAssets(_ action: @escaping () -> Void) -> Bool {
        guard !analysisAssets.ready else { return false }
        pendingAssetAction = action
        analysisAssets.check()
        return true
    }

    func retryPreparation() {
        guard !isShuttingDown else { return }
        if modelDirectory == nil { modelSetup.download() }
        analysisAssets.check()
    }
}
