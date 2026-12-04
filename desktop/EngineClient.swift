import Foundation

protocol EngineCalling: Sendable {
    func resetCancellation()
    func cancel()
    func shutdown() async
    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
}

extension EngineCalling {
    func call(workspace: URL, arguments: [String]) async throws -> Data {
        try await call(workspace: workspace, arguments: arguments) { _ in }
    }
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
    }
    private let executable: URL
    private let condition = NSCondition()
    private var active: [UUID: Active] = [:]
    private var stopRequested = false
    private var closing = false

    init(resources: EngineResources) { executable = resources.executable }
    convenience init(resources: URL) { self.init(resources: EngineResources(root: resources)) }

    func resetCancellation() {
        condition.lock()
        defer { condition.unlock() }
        stopRequested = false
    }
    func cancel() {
        condition.lock()
        stopRequested = true
        let processes = active.values.filter { !$0.live }.map(\.process)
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
    private func register(_ process: Runner, live: Bool, command: String) throws -> UUID {
        condition.lock()
        defer { condition.unlock() }
        guard !closing && (live || !stopRequested) else {
            throw EngineFailure(
                command: command, status: 143, termination: closing ? .shutdown : .cancelled,
                diagnostics: "", log: nil)
        }
        let id = UUID()
        active[id] = Active(process: process, live: live)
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
        "inventory", "status", "people", "suggest-people", "profile", "connected-profile",
        "published-profile", "preview-context-discovery", "workflow-status", "pilot-status",
        "evidence", "visual-status", "sample-status", "inspect",
    ]
    private static let independentCommands = cancellableReads.union([
        "refine-people", "review-profile", "extract", "feedback", "undo", "exclude",
    ])

    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        guard let command = arguments.first else {
            throw EngineFailure(
                command: "", status: 1, termination: .launch,
                diagnostics: "Missing engine command.", log: nil)
        }
        let live = Self.independentCommands.contains(command)
        let cancellable = Self.cancellableReads.contains(command)
        let process = Runner()
        let id = try register(process, live: live, command: command)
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
