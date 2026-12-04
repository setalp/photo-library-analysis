import AppKit
import SwiftUI

private struct PilotMilestone: Identifiable {
    let title: String
    let stages: [PipelineStage]
    var id: PipelineStage { stages[0] }

    static let all = [
        Self(title: "Import", stages: [.import]),
        Self(
            title: "Prepare",
            stages: [
                .candidates, .scoutBootstrap, .expandProbes,
                .scoutFinal, .earlyDocuments, .preview,
            ]),
        Self(title: "Face review", stages: [.faceReview]),
        Self(title: "Analyze", stages: [.freeze, .observe, .mainDocuments, .context, .documents]),
        Self(title: "Report", stages: [.reconcile, .export]),
    ]
}

struct AtlasView: View {
    @ObservedObject var model: AtlasModel
    @ObservedObject var setup: ModelSetup
    @Environment(\.openWindow) private var openWindow
    @Environment(\.dismissWindow) private var dismissWindow
    @State private var sample = 1
    @State private var showingRunOptions = false

    init(model: AtlasModel) {
        self.model = model
        self.setup = model.modelSetup
    }

    private var reviewing: Bool { model.pilotState == .awaitingFaceReview }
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

            Spacer(minLength: 20)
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
                if model.modelDirectory == nil && !model.analysisActive && !model.restoringRun {
                    ModelSetupView(setup: setup)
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
            Spacer(minLength: 20)

            PilotProgressBar(
                phase: model.pilotPhase,
                completed: model.completedPilotPhases,
                state: model.pilotState,
                running: model.busy,
                phaseFraction: model.pilotPhaseFraction,
                eta: model.overallETA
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

    private var illustration: String {
        if reviewing { return "person.2.crop.square.stack" }
        if model.pilotFinished { return "doc.text" }
        if needsResume { return "pause.circle" }
        if model.working || model.restoringRun { return "photo.stack" }
        return "photo.on.rectangle"
    }

    private var title: String {
        if model.restoringRun { return "Loading your run…" }
        if reviewing { return "People ready for review" }
        if model.pilotFinished {
            return model.publishedReport == nil ? "Analysis finished" : "Your report is ready"
        }
        if needsResume { return "Analysis paused" }
        if model.hasFreshPipeline || model.busy { return "Analyzing your library" }
        if model.modelDirectory == nil { return "Set up Library Atlas" }
        return "Analyze your photo library"
    }

    private var description: String? {
        if reviewing {
            return
                "Name familiar people, merge matching groups, and mark yourself. Then tell Atlas you’re done."
        }
        if model.pilotFinished && model.publishedReport == nil {
            return "Atlas couldn’t publish a report for this run."
        }
        if model.hasFreshPipeline && !model.pilotFinished {
            return "\(model.percent)% sample · Analysis on this Mac"
        }
        if !model.working && !model.pilotFinished && model.modelDirectory != nil {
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
                    Button("Give feedback") { openWindow(id: "face-feedback") }
                        .buttonStyle(.borderedProminent)
                    Button("Feedback completed") {
                        if model.finishFaceReview() { dismissWindow(id: "face-feedback") }
                    }
                    .buttonStyle(.bordered)
                    .disabled(!model.canFinishFaceReview)
                }
                .controlSize(.large)
                .disabled(model.working)
                if model.personToEdit != nil {
                    Text("Save or discard the open person review before completing feedback.")
                        .font(.caption).foregroundStyle(.secondary)
                }
                if model.error != nil && !model.working { newRunButton }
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
                    Button("Resume run", action: model.resumePilot)
                        .buttonStyle(.borderedProminent)
                        .controlSize(.large)
                        .disabled(model.modelDirectory == nil)
                    newRunButton
                }
            } else if !model.hasFreshPipeline && !model.working && model.modelDirectory != nil {
                sampleControls
            }
        }
    }

    private var newRunButton: some View {
        Button("Start a new run…") { showingRunOptions = true }
            .disabled(model.modelDirectory == nil)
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
    let eta: Double?

    var body: some View {
        VStack(spacing: 0) {
            Divider()
            VStack(alignment: .leading, spacing: 13) {
                HStack {
                    Text("Run progress").font(.subheadline.weight(.semibold))
                    Spacer()
                    Text(timeLabel).font(.callout).foregroundStyle(.secondary).monospacedDigit()
                }
                HStack(alignment: .top, spacing: 12) {
                    ForEach(PilotMilestone.all) { milestone in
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
            }
            .padding(.horizontal, 28)
            .padding(.vertical, 19)
        }
        .background(Color(nsColor: .controlBackgroundColor))
    }

    private var timeLabel: String {
        if state == .awaitingFaceReview && !running { return "Waiting for your feedback" }
        if phase == .finished {
            return state == .complete ? "Complete" : "Finished with coverage gaps"
        }
        if running {
            guard let eta, eta.isFinite, eta > 0 else { return "Estimating total time…" }
            let minutes = Int(ceil(eta / 60))
            let duration = Duration.seconds(minutes * 60).formatted(
                .units(allowed: [.hours, .minutes], width: .abbreviated, maximumUnitCount: 2)
            )
            return "About \(duration) remaining"
        }
        return phase == nil ? "Ready to start" : "Paused"
    }
}

struct FaceFeedbackWindow: View {
    @ObservedObject var model: AtlasModel

    var body: some View {
        PeopleReviewSection(model: model)
            .frame(minWidth: 650, minHeight: 470)
            .sheet(item: $model.personToEdit) { person in
                PersonReviewView(model: model, person: person).equatable()
            }
    }
}
