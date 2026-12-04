import SwiftUI

struct ModelSetupView: View {
    @ObservedObject var setup: ModelSetup

    var body: some View {
        VStack(spacing: 12) {
            Text("Prepare local analysis").font(.headline)
            Text(
                "Atlas needs a one-time model download. Your photos and analysis stay on this Mac."
            )
            .font(.callout).foregroundStyle(.secondary)
            switch setup.state {
            case .checking:
                ProgressView("Checking the local model…")
            case .verifying(let file, let total):
                ProgressView("Verifying model files (\(file) of \(total))…")
            case .downloading(let completed, let total):
                ProgressView(value: Double(completed), total: Double(total))
                Text("\(size(completed)) of \(size(total)) downloaded")
                    .font(.caption).monospacedDigit()
            case .failed(let message):
                Text(message).font(.callout).foregroundStyle(.red).textSelection(.enabled)
            case .paused:
                Text("Setup paused. Downloaded files are saved.").font(.callout).foregroundStyle(
                    .secondary)
            case .missing:
                Text("Model download: \(size(setup.totalBytes))")
                    .font(.callout).foregroundStyle(.secondary)
            case .ready:
                Label("Ready for local analysis", systemImage: "checkmark.circle")
            }
            if setup.busy {
                Button("Pause setup", action: setup.pause)
            } else if setup.canPrepare && setup.state != .ready {
                Button(buttonTitle) { setup.download() }
                    .buttonStyle(.borderedProminent)
            }
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: 460)
        .padding(18)
        .background(.quaternary.opacity(0.35), in: RoundedRectangle(cornerRadius: 12))
    }

    private var buttonTitle: String {
        if setup.usesOverride { return "Check local model again" }
        switch setup.state {
        case .paused: return "Resume setup"
        case .failed: return "Retry setup"
        default: return "Download model"
        }
    }
    private func size(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
}
