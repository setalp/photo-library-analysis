import Combine
import Foundation

enum ModelSetupState: Equatable {
    case missing, checking, paused, ready
    case downloading(Int64, Int64)
    case verifying(Int, Int)
    case failed(String)
}

enum AtlasHardware {
    static var supportedArchitecture: Bool {
        #if arch(arm64)
            return true
        #else
            return false
        #endif
    }
    static func issue(
        appleSilicon: Bool = supportedArchitecture,
        memory: UInt64 = ProcessInfo.processInfo.physicalMemory,
        macOSMajor: Int = ProcessInfo.processInfo.operatingSystemVersion.majorVersion
    ) -> String? {
        guard appleSilicon, macOSMajor >= 15, memory >= 16 * 1024 * 1024 * 1024 else {
            return
                "Analysis requires an Apple Silicon Mac (M1 or later), macOS 15 or later, and at least 16 GB of memory. You can still open saved reports."
        }
        return nil
    }
}

@MainActor final class ModelSetup: ObservableObject {
    @Published private(set) var state = ModelSetupState.missing
    @Published private(set) var directory: URL?
    @Published private(set) var busy = false
    let installer: ModelInstaller?
    let requirementError: String?
    private let configurationError: String?
    private var task: Task<Void, Never>?
    private var generation: UUID?
    var onReady: ((URL) -> Void)?

    var totalBytes: Int64 { installer?.manifest.totalBytes ?? 0 }
    var canPrepare: Bool { requirementError == nil && installer != nil && !busy }
    var usesOverride: Bool { installer?.overrideDirectory != nil }

    init(
        installer: ModelInstaller?, requirementError: String? = AtlasHardware.issue(),
        configurationError: String? = nil
    ) {
        self.installer = installer
        self.requirementError = requirementError
        self.configurationError = configurationError
        if let error = requirementError ?? configurationError { state = .failed(error) }
    }

    convenience init(resources: EngineResources) {
        do {
            let manifest = try ModelManifest(data: Data(contentsOf: resources.modelManifest))
            let environment = ProcessInfo.processInfo.environment
            let base: URL
            if let root = environment["ATLAS_MODEL_ROOT"], !root.isEmpty {
                base = URL(
                    fileURLWithPath: (root as NSString).expandingTildeInPath, isDirectory: true)
            } else {
                base = FileManager.default.urls(
                    for: .applicationSupportDirectory, in: .userDomainMask)[0]
                    .appendingPathComponent("LibraryAtlas/Models", isDirectory: true)
            }
            let override = environment["ATLAS_MODEL_DIR"].flatMap { value -> URL? in
                guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                    return nil
                }
                return URL(
                    fileURLWithPath: (value as NSString).expandingTildeInPath, isDirectory: true)
            }
            self.init(
                installer: ModelInstaller(
                    manifest: manifest, root: base, overrideDirectory: override))
        } catch {
            self.init(
                installer: nil,
                configurationError:
                    "The model setup files are missing or invalid. Reinstall Library Atlas. \(error.localizedDescription)"
            )
        }
    }

    func check() { start(download: false) }
    func download() { start(download: true) }
    func pause() { task?.cancel() }
    func wait() async { await task?.value }

    private func start(download: Bool) {
        guard !busy else { return }
        guard let installer, requirementError == nil else {
            state = .failed(
                requirementError ?? configurationError
                    ?? "Reinstall Library Atlas to restore its model setup files.")
            return
        }
        directory = nil
        busy = true
        state = .checking
        let token = UUID()
        generation = token
        task = Task { [weak self] in
            let worker = Task.detached {
                try await installer.prepare(download: download) { [weak self] progress in
                    await self?.update(progress, generation: token)
                }
            }
            do {
                let directory = try await withTaskCancellationHandler {
                    try await worker.value
                } onCancel: {
                    worker.cancel()
                }
                guard let self else { return }
                self.generation = nil
                self.busy = false
                self.task = nil
                if Task.isCancelled {
                    self.state = .paused
                    return
                }
                self.directory = directory
                self.state = directory == nil ? .missing : .ready
                if let directory { self.onReady?(directory) }
            } catch {
                guard let self else { return }
                self.generation = nil
                self.busy = false
                self.task = nil
                if Task.isCancelled || error is CancellationError {
                    self.state = .paused
                } else {
                    self.state = .failed(error.localizedDescription)
                }
            }
        }
    }

    private func update(_ progress: ModelInstallProgress, generation token: UUID) {
        guard generation == token else { return }
        switch progress {
        case .downloading(let completed, let total): state = .downloading(completed, total)
        case .verifying(let file, let total): state = .verifying(file, total)
        }
    }
}
