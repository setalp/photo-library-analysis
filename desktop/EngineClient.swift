import Foundation

protocol EngineCalling: Sendable {
    func resetCancellation()
    func cancel()
    func shutdown() async
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    /// A caller with its own Stop/reset state over the same engine, so one window's
    /// Stop or reset never affects another window's work.
    func scoped() -> any EngineCalling
}

extension EngineCalling {
    func call(workspace: URL, arguments: [String]) async throws -> Data {
        try await call(workspace: workspace, arguments: arguments) { _ in }
    }
    func scoped() -> any EngineCalling { self }
}

struct EngineFailure: Error, LocalizedError, CustomNSError, Sendable {
    let command: String
    let status: Int32
    let termination: EngineTermination
    let diagnostics: String
    let log: URL?
    static var errorDomain: String { "LibraryAtlas.Engine" }
    var errorCode: Int { Int(status) }
    var errorUserInfo: [String: Any] { [NSLocalizedDescriptionKey: errorDescription!] }
    var errorDescription: String? {
        for line in diagnostics.split(separator: "\n").reversed() {
            let text = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !text.isEmpty else { continue }
            if let row = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]
            {
                if let message = row["error"] as? String, !message.isEmpty { return message }
                continue
            }
            // Preserve plain launch/engine diagnostics, not a trailing progress record.
            if !text.hasPrefix("{") { return text }
        }
        switch termination {
        case .signal:
            return "Local processing was interrupted (signal \(status)). Saved work is preserved."
        case .launch: return "The local processing engine could not start."
        case .cancelled, .shutdown: return "Local processing was stopped. Saved work is preserved."
        case .exit:
            return "Local processing failed (exit status \(status)). Saved work is preserved."
        }
    }
}

final class EngineClient: EngineCalling, @unchecked Sendable {
    private struct Active {
        let process: Runner
        let live: Bool
        let scope: UUID
    }
    private let executable: URL
    private let condition = NSCondition()
    private var active: [UUID: Active] = [:]
    /// Scopes whose Stop is in effect. Shutdown still reaches every scope.
    private var stopped: Set<UUID> = []
    private var closing = false
    private let mainScope = UUID()

    init(resources: EngineResources) { executable = resources.executable }
    convenience init(resources: URL) { self.init(resources: EngineResources(root: resources)) }

    func resetCancellation() { resetCancellation(scope: mainScope) }
    func cancel() { cancel(scope: mainScope) }
    func scoped() -> any EngineCalling { EngineScope(client: self) }

    fileprivate func resetCancellation(scope: UUID) {
        condition.lock()
        defer { condition.unlock() }
        stopped.remove(scope)
    }
    fileprivate func cancel(scope: UUID) {
        condition.lock()
        stopped.insert(scope)
        let processes = active.values.filter { !$0.live && $0.scope == scope }.map(\.process)
        condition.unlock()
        for process in processes { process.cancel() }
    }
    func shutdown() async {
        await Task.detached { self.shutdownAndWait() }.value
    }
    private func shutdownAndWait() {
        condition.lock()
        closing = true
        let processes = active.values.map(\.process)
        condition.unlock()
        for process in processes { process.cancel() }
        condition.lock()
        while !active.isEmpty { condition.wait() }
        condition.unlock()
    }
    private func register(_ process: Runner, live: Bool, scope: UUID, command: String) throws
        -> UUID
    {
        condition.lock()
        defer { condition.unlock() }
        guard !closing && (live || !stopped.contains(scope)) else {
            throw EngineFailure(
                command: command, status: 143, termination: closing ? .shutdown : .cancelled,
                diagnostics: "", log: nil)
        }
        let id = UUID()
        active[id] = Active(process: process, live: live, scope: scope)
        return id
    }
    private func finished(_ id: UUID) {
        condition.lock()
        defer { condition.unlock() }
        active.removeValue(forKey: id)
        condition.broadcast()
    }

    /// View cancellation stops reads. Explicit stop/shutdown owns durable edits.
    private static let cancellableReads: Set<String> = [
        "review-snapshot", "face-thumbnails", "inventory", "status", "people", "suggest-people",
        "pilot-status",
        "evidence", "visual-status", "sample-status", "inspect",
        "published-dossier", "publication-evidence", "publication-source-evidence",
        "extract-publication-source", "animal-model-status",
        "map-work-status",
        "publication-status",
        "list-map-packs",
        "analysis-assets-status", "animal-review", "animal-review-thumbnails",
        "cloud-pack",
    ]
    private static let independentCommands = cancellableReads.union([
        "review-change", "refine-people", "extract", "feedback", "undo",
        "locate-publication-source",
        "import-map-pack", "remove-map-pack", "prepare-animal-model",
        "install-analysis-assets", "animal-feedback", "export-dossier",
    ])

    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        try await call(
            scope: mainScope, workspace: workspace, arguments: arguments, onProgress: onProgress)
    }

    fileprivate func call(
        scope: UUID, workspace: URL, arguments: [String],
        onProgress: @escaping @Sendable (String) -> Void
    ) async throws -> Data {
        guard let command = arguments.first else {
            throw EngineFailure(
                command: "", status: 1, termination: .launch,
                diagnostics: "Missing engine command.", log: nil)
        }
        let live = Self.independentCommands.contains(command)
        let cancellable = Self.cancellableReads.contains(command)
        let process = Runner()
        let id = try register(process, live: live, scope: scope, command: command)
        defer { finished(id) }
        let executable = executable
        let log =
            live
            ? nil : workspace.appendingPathComponent("analysis-\(command)-\(UUID().uuidString).log")
        let result = try await withTaskCancellationHandler {
            if cancellable { try Task.checkCancellation() }
            let result = await Task.detached {
                process.run(
                    executable: executable, arguments: ["--work", workspace.path] + arguments,
                    logURL: log, preventSleep: !live, onProgress: onProgress)
            }.value
            if cancellable { try Task.checkCancellation() }
            return result
        } onCancel: {
            if cancellable { process.cancel() }
        }
        guard result.status == 0 else {
            throw EngineFailure(
                command: command, status: result.status, termination: result.termination,
                diagnostics: result.stderr, log: log)
        }
        return result.stdout
    }
}

/// One window's view of the shared engine: its own Stop/reset state, with
/// processes still owned (and shut down) by the app-wide client.
private final class EngineScope: EngineCalling, Sendable {
    private let client: EngineClient
    private let id = UUID()
    init(client: EngineClient) { self.client = client }
    func resetCancellation() { client.resetCancellation(scope: id) }
    func cancel() { client.cancel(scope: id) }
    func shutdown() async {}
    func scoped() -> any EngineCalling { client.scoped() }
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        try await client.call(
            scope: id, workspace: workspace, arguments: arguments, onProgress: onProgress)
    }
}
