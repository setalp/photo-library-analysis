import AppKit
import SwiftUI

private struct PilotMilestone: Identifiable {
    let title: String
    let stages: [PipelineStage]
    var id: PipelineStage { stages[0] }

    static func all(combined: Bool, regional: Bool) -> [Self] {
        [
            Self(title: "Import", stages: [.import]),
            Self(
                title: "Prepare",
                stages: (regional ? [.regionalAssets] : []) + [
                    .candidates, .scoutBootstrap, .expandProbes,
                    .scoutFinal,
                ] + (combined ? [] : [.earlyDocuments, .preview])
            ),
            Self(title: "Feedback", stages: [.faceReview]),
            Self(
                title: "Analyze",
                stages: (combined ? [.earlyDocuments, .preview] : []) + [
                    .freeze, .observe, .mainDocuments, .context, .documents,
                ]),
            Self(title: "Report", stages: [.reconcile, .export]),
        ]
    }
}

struct AtlasView: View {
    @ObservedObject var model: AtlasModel
    @ObservedObject var setup: ModelSetup
    @ObservedObject var assets: AnalysisAssetSetup
    @ObservedObject var animals: AnimalReviewState
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var sample = 1
    @State private var showingRunOptions = false
    @State private var confirmingOwnerless = false

    init(model: AtlasModel) {
        self.model = model
        self.setup = model.modelSetup
        self.assets = model.analysisAssets
        self.animals = model.animalReview
    }

    /// A run blocked by changed workers or model shows why instead of a
    /// review whose Continue could never succeed.
    private var reviewing: Bool {
        model.pilotState == .awaitingFaceReview && model.pipelineBlockedReason == nil
    }
    private var needsResume: Bool {
        model.hasFreshPipeline && !model.working && !reviewing && !model.pilotFinished
    }

    var body: some View {
        VStack(spacing: 0) {
            Label("Library Atlas", systemImage: "photo.on.rectangle.angled")
                .font(.headline)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 28)
                .padding(.top, 15)

            ScrollView {
                VStack(spacing: 18) {
                    Image(systemName: illustration)
                        .font(.system(size: 32, weight: .medium))
                        .foregroundStyle(.tint)
                        .frame(width: 72, height: 72)
                        .background(.tint.opacity(0.10), in: RoundedRectangle(cornerRadius: 22))
                        .accessibilityHidden(true)
                    Text(title)
                        .font(.system(size: 36, weight: .semibold, design: .rounded))
                        .accessibilityAddTraits(.isHeader)
                    if let description {
                        Text(description)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: 410)
                    }
                    controls
                        .padding(.top, 5)
                    if !model.analysisActive && !model.restoringRun
                        && (model.modelDirectory == nil || !assets.ready)
                    {
                        preparationStatus
                    }
                    if let error = model.error, !model.working {
                        Text(Self.errorMessage(error))
                            .font(.callout)
                            .foregroundStyle(.red)
                            .lineLimit(4)
                            .textSelection(.enabled)
                            .frame(maxWidth: 460)
                    }
                }
                .multilineTextAlignment(.center)
                .padding(.horizontal, 24)
                .padding(.vertical, 24)
                .frame(maxWidth: .infinity)
            }

            PilotProgressBar(
                phase: model.pilotPhase,
                completed: model.completedPilotPhases,
                state: model.pilotState,
                running: model.busy,
                phaseFraction: model.pilotPhaseFraction,
                activity: model.pilotActivity,
                requestSeconds: model.pilotRequestSeconds,
                eta: model.overallETA,
                etaKind: model.etaKind, etaBasis: model.etaBasis,
                machineSlowed: model.machineSlowed,
                powerNotice: model.powerNotice,
                unobservedPhotos: model.unobservedPhotos,
                combinedFeedback: model.hasCombinedFeedback,
                regionalPreparation: model.runVersion == "atlas-feedback-dossier-4"
            )
        }
        .frame(minWidth: 640, minHeight: 480)
        .background(Color(nsColor: .windowBackgroundColor))
        .onChange(of: model.showingConnectedProfile) { _, requested in
            if requested, let report = model.publishedReport { showReport(report) }
            if requested { model.showingConnectedProfile = false }
        }
        .onChange(of: model.showingFaceFeedback) { _, requested in
            if requested {
                openWindow(id: "face-feedback")
                model.showingFaceFeedback = false
            }
        }
    }

    @ViewBuilder private var preparationStatus: some View {
        if case .failed(let message) = setup.state, model.modelDirectory == nil {
            Text(message).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                .frame(maxWidth: 460)
            if setup.canPrepare { Button("Try again", action: model.retryPreparation) }
        } else if let error = assets.error {
            Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                .frame(maxWidth: 460)
            Button("Try again", action: model.retryPreparation)
        } else if case .downloading(let completed, let total) = setup.state {
            ProgressView(value: Double(completed), total: Double(total))
                .frame(maxWidth: 300).accessibilityLabel("Preparing Library Atlas")
        } else {
            ProgressView("Preparing Library Atlas…").controlSize(.small)
        }
    }

    private var illustration: String {
        if reviewing { return "person.2.crop.square.stack" }
        if model.pilotFinished { return "doc.text" }
        if needsResume { return "pause.circle" }
        if model.working || model.restoringRun { return "photo.stack" }
        return "photo.on.rectangle"
    }

    private var title: String {
        if model.restoringRun { return "Loading your run…" }
        if reviewing {
            return model.hasCombinedFeedback
                ? "People and animals are ready" : "People ready for review"
        }
        if model.pilotFinished {
            return model.publishedReport == nil ? "Analysis finished" : "Your report is ready"
        }
        if needsResume {
            return model.pipelineBlockedReason == nil
                ? "Analysis paused" : "This run can’t continue"
        }
        if model.hasFreshPipeline || model.busy { return "Analyzing your library" }
        if model.modelDirectory == nil || !assets.ready { return "Getting ready…" }
        return "Analyze your photo library"
    }

    private var description: String? {
        if reviewing {
            return
                model.hasCombinedFeedback
                ? "Name important people and pets, merge matching groups, and mark ‘This is me’. Then continue analysis. You can leave other groups unnamed."
                : "Name familiar people, merge matching groups, and mark yourself. Then tell Atlas you’re done."
        }
        if model.pilotFinished && model.publishedReport == nil {
            return "Atlas couldn’t publish a report for this run."
        }
        if needsResume, let reason = model.pipelineBlockedReason { return reason }
        if model.hasFreshPipeline && !model.pilotFinished {
            return "\(model.percent)% sample · Analysis on this Mac"
        }
        if !model.working && !model.pilotFinished && model.modelDirectory != nil {
            if !assets.ready {
                return "Atlas is preparing automatically. Your analysis will stay on this Mac."
            }
            return "Choose a sample size, then select your Google Photos export."
        }
        return nil
    }

    @ViewBuilder private var controls: some View {
        if !model.restoringRun {
            if model.analysisActive {
                Button("Stop run", action: model.stop)
                    .buttonStyle(.bordered)
                    .disabled(model.isShuttingDown)
            } else if reviewing {
                HStack(spacing: 12) {
                    Button(
                        model.hasCombinedFeedback ? "Review people and animals" : "Give feedback"
                    ) { openWindow(id: "face-feedback") }
                    .buttonStyle(.borderedProminent)
                    Button(model.hasCombinedFeedback ? "Continue analysis" : "Feedback completed") {
                        if model.continuesWithoutOwner {
                            confirmingOwnerless = true
                        } else if model.finishFaceReview() {
                            dismissWindow(id: "face-feedback")
                        }
                    }
                    .buttonStyle(.bordered)
                    .disabled(!model.canFinishFaceReview)
                    .modifier(
                        OwnerlessContinueConfirmation(
                            model: model, isPresented: $confirmingOwnerless
                        ) { dismissWindow(id: "face-feedback") })
                }
                .controlSize(.large)
                .disabled(model.working)
                if model.personToEdit != nil || model.animalToEdit != nil {
                    Text("Save or discard the open editor before continuing analysis.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if model.continuesWithoutOwner {
                    Text(
                        "No faces were found in the sampled photos that could be read, so the report will have no owner. To get a dossier about you, start a new run with a larger sample."
                    )
                    .font(.caption).foregroundStyle(.secondary)
                } else if !model.ownerChosen {
                    Text(
                        "Mark one person as ‘This is me’ to continue. The report is about you. Not in these photos? Start a new run with a larger sample."
                    )
                    .font(.caption).foregroundStyle(.secondary)
                }
                // Always offered here: someone not among the faces found
                // has no one to mark and needs another way forward.
                if !model.working { newRunButton }
            } else if model.pilotFinished {
                VStack(spacing: 12) {
                    if let report = model.publishedReport {
                        Button("View report") { showReport(report) }
                            .buttonStyle(.borderedProminent)
                            .controlSize(.large)
                            .keyboardShortcut(.defaultAction)
                    }
                    newRunButton
                }
                .disabled(model.working)
            } else if needsResume {
                VStack(spacing: 12) {
                    if model.pipelineBlockedReason == nil {
                        Button("Resume run", action: model.resumePilot)
                            .buttonStyle(.borderedProminent)
                            .controlSize(.large)
                            .disabled(model.modelDirectory == nil)
                    }
                    newRunButton
                }
            } else if !model.hasFreshPipeline && !model.working && model.modelDirectory != nil
                && assets.ready
            {
                sampleControls
            }
            if !model.pilotFinished, let report = model.publishedReport {
                Button("Open saved report") { showReport(report) }
                    .buttonStyle(.borderedProminent)
                    .help("Read the last committed report while analysis continues.")
            }
        }
    }

    private var newRunButton: some View {
        Button("Start a new run…") { showingRunOptions = true }
            .disabled(model.modelDirectory == nil || !assets.ready)
            .popover(isPresented: $showingRunOptions) {
                VStack(alignment: .leading, spacing: 14) {
                    Text("Choose a sample size").font(.headline)
                    Text("Your previous run and its saved results will be kept.")
                        .font(.caption).foregroundStyle(.secondary)
                    sampleControls
                }.padding(18)
            }
    }

    private var sampleControls: some View {
        HStack(spacing: 12) {
            HStack(spacing: 2) {
                ForEach([1, 2, 5, 10], id: \.self) { size in
                    Button {
                        sample = size
                    } label: {
                        Text("\(size)%")
                            .font(.callout.weight(sample == size ? .semibold : .medium))
                            .monospacedDigit()
                            .frame(width: 47, height: 30)
                            .foregroundStyle(sample == size ? Color.accentColor : Color.primary)
                            .background(
                                sample == size ? Color.accentColor.opacity(0.12) : .clear,
                                in: RoundedRectangle(cornerRadius: 7)
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(sample == size ? .isSelected : [])
                }
            }
            .padding(4)
            .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 10))
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Sample size")
            Button("Start run") {
                showingRunOptions = false
                model.choosePilot(sample: sample)
            }
            .buttonStyle(.borderedProminent)
            .keyboardShortcut(.defaultAction)
        }
        .controlSize(.large)
    }

    private func showReport(_ report: URL) {
        openWindow(id: "connected-profile", value: report)
    }

    private static func errorMessage(_ error: String) -> String {
        for line in error.split(separator: "\n").reversed() {
            if let body = try? JSONSerialization.jsonObject(with: Data(line.utf8))
                as? [String: Any],
                let message = body["error"] as? String
            {
                return message
            }
        }
        return error.split(separator: "\n").last.map(String.init) ?? error
    }
}

private struct PilotProgressBar: View {
    let phase: PipelineStage?
    let completed: Set<PipelineStage>
    let state: RunState?
    let running: Bool
    let phaseFraction: Double
    let activity: String?
    let requestSeconds: Int?
    let eta: Double?
    let etaKind: String?
    let etaBasis: String?
    let machineSlowed: Bool
    var powerNotice: String? = nil
    let unobservedPhotos: Int
    let combinedFeedback: Bool
    let regionalPreparation: Bool

    var body: some View {
        VStack(spacing: 0) {
            Divider()
            VStack(alignment: .leading, spacing: 13) {
                HStack {
                    Text("Run progress").font(.subheadline.weight(.semibold))
                    Spacer()
                    Text(timeLabel).font(.callout).foregroundStyle(.secondary).monospacedDigit()
                        .help(etaBasis ?? "Time estimates improve as analysis progresses.")
                }
                if running && state != .awaitingFaceReview && state?.isFinished != true {
                    if let activity {
                        Text(activity).font(.callout).monospacedDigit()
                    }
                    if let seconds = requestSeconds {
                        Text("Still processing the current request · \(seconds)s elapsed")
                            .font(.footnote).foregroundStyle(.secondary).monospacedDigit()
                    }
                }
                if machineSlowed && running {
                    Label(
                        "This Mac has slowed down, probably from heat. Analysis continues; a cooler spot or a stand helps.",
                        systemImage: "thermometer.high"
                    )
                    .font(.footnote).foregroundStyle(.secondary)
                }
                if let powerNotice {
                    Label(powerNotice, systemImage: "powerplug")
                        .font(.footnote).foregroundStyle(.secondary)
                }
                if unobservedPhotos > 0 && phase == .finished {
                    Label(
                        "\(unobservedPhotos) selected photos could not be analysed. The report uses the rest.",
                        systemImage: "exclamationmark.triangle"
                    )
                    .font(.footnote).foregroundStyle(.secondary)
                }
                HStack(alignment: .top, spacing: 12) {
                    ForEach(
                        PilotMilestone.all(
                            combined: combinedFeedback, regional: regionalPreparation)
                    ) { milestone in
                        let finished = milestone.stages.filter(completed.contains).count
                        let done = finished == milestone.stages.count
                        let current = phase.map { milestone.stages.contains($0) } ?? false
                        VStack(alignment: .leading, spacing: 8) {
                            GeometryReader { track in
                                Capsule()
                                    .fill(Color.secondary.opacity(0.18))
                                    .overlay(alignment: .leading) {
                                        if done || current {
                                            let inProgress = current && !done ? phaseFraction : 0
                                            let portion =
                                                (Double(finished) + inProgress)
                                                / Double(milestone.stages.count)
                                            Capsule()
                                                .fill(Color.accentColor)
                                                .frame(width: max(5, track.size.width * portion))
                                        }
                                    }
                            }
                            .frame(height: 5)
                            Label(
                                milestone.title,
                                systemImage: done
                                    ? "checkmark.circle.fill"
                                    : current ? "circle.inset.filled" : "circle"
                            )
                            .font(.caption.weight(done || current ? .semibold : .regular))
                            .foregroundStyle(done || current ? Color.primary : Color.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityElement(children: .ignore)
                        .accessibilityLabel(milestone.title)
                        .accessibilityValue(
                            done ? "Complete" : current ? "Current stage" : "Upcoming")
                    }
                }
                if phase == .regionalAssets {
                    Text(
                        "Regional package choices are visible to their public distributor. Analysis and map lookup stay local after preparation."
                    )
                    .font(.caption).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.horizontal, 28)
            .padding(.vertical, 19)
        }
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private var timeLabel: String {
        PilotTimeLabel.text(phase: phase, state: state, running: running, eta: eta, kind: etaKind)
    }
}

// Keep timing scope explicit: early estimates cover known images, not future discovery.
enum PilotTimeLabel {
    static func text(
        phase: PipelineStage?, state: RunState?, running: Bool, eta: Double?, kind: String?
    ) -> String {
        if state == .awaitingFaceReview { return "Waiting for your feedback" }
        if phase == .finished {
            if state?.isFinished != true {
                return running ? "Checking the saved report…" : "Paused"
            }
            return state == .complete ? "Complete" : "Finished with coverage gaps"
        }
        guard running else { return phase == nil ? "Ready to start" : "Paused" }
        guard let eta, eta.isFinite, eta > 0 else {
            switch phase {
            case .import: return "Reading archives…"
            case .regionalAssets: return "Preparing local maps…"
            case .candidates, .scoutBootstrap, .expandProbes, .scoutFinal, .faceReview:
                return "Preparing people and animals…"
            case .earlyDocuments, .mainDocuments, .context, .documents:
                return "Connecting evidence…"
            case .reconcile, .export: return "Preparing your report…"
            default: return "Preparing analysis…"
            }
        }
        let minutes = Int(min(100_000_000, ceil(eta / 60)))
        let duration = Duration.seconds(minutes * 60).formatted(
            .units(allowed: [.hours, .minutes], width: .abbreviated, maximumUnitCount: 2))
        if kind == "initial_images" { return "Initial image estimate: about \(duration)" }
        if kind == "measured_images" { return "Images: about \(duration) remaining" }
        if kind == "scan_and_images" { return "Scanning photos: about \(duration) remaining" }
        if kind == "report" { return "Writing the report: at most about \(duration) remaining" }
        return "About \(duration) remaining"
    }
}

/// A completed face scan that found no face leaves no one to mark as
/// “This is me”: Continue then makes a report with no owner, and people
/// can’t be changed afterwards, so the app asks first.
struct OwnerlessContinueConfirmation: ViewModifier {
    let model: AtlasModel
    @Binding var isPresented: Bool
    let onContinue: () -> Void

    func body(content: Content) -> some View {
        content.confirmationDialog(
            "Continue without an owner?", isPresented: $isPresented
        ) {
            Button("Continue without an owner") {
                if model.finishFaceReview() { onContinue() }
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(
                "No faces were found in the photos sampled, so no one can be marked as ‘This is me’ and the report will have no owner. To get a dossier about you, start a new run with a larger sample instead."
            )
        }
    }
}

struct FaceFeedbackWindow: View {
    @ObservedObject var model: AtlasModel
    @ObservedObject private var animals: AnimalReviewState
    init(model: AtlasModel) {
        self.model = model
        self.animals = model.animalReview
    }

    var body: some View {
        PeopleReviewSection(model: model, includesAnimals: model.hasCombinedFeedback)
            .frame(minWidth: 700, minHeight: 600)
            .sheet(item: $model.personToEdit) { person in
                PersonReviewView(model: model, person: person).equatable()
            }
            .sheet(item: $model.animalToEdit) { group in
                AnimalReviewEditor(model: model, group: group)
            }
            .task {
                if model.hasCombinedFeedback && animals.snapshot == nil && !animals.loading {
                    try? await model.refreshAnimals()
                }
            }
    }
}
