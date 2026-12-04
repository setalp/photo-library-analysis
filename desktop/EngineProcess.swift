import Darwin
import Foundation

struct Outcome: Sendable {
    var status: Int32
    var stdout: Data
    var stderr: String
    var termination: EngineTermination = .exit
}
enum EngineTermination: Sendable { case exit, signal, launch, cancelled, shutdown }

/// An oversized stderr record is still logged, but never buffered as progress.
struct ProgressLines {
    static let maximumBytes = 64 * 1024
    private var pending = Data()
    private var discarding = false
    var bufferedBytes: Int { pending.count }

    private mutating func append(_ bytes: Data.SubSequence) {
        guard !discarding else { return }
        guard pending.count + bytes.count <= Self.maximumBytes else {
            pending.removeAll(keepingCapacity: true)
            discarding = true
            return
        }
        pending.append(contentsOf: bytes)
    }
    mutating func consume(_ bytes: Data, emit: (String) -> Void) {
        var start = bytes.startIndex
        while let newline = bytes[start...].firstIndex(of: 10) {
            append(bytes[start..<newline])
            if !discarding { emit(String(decoding: pending, as: UTF8.self)) }
            pending.removeAll(keepingCapacity: true)
            discarding = false
            start = bytes.index(after: newline)
        }
        append(bytes[start...])
    }
    mutating func finish(emit: (String) -> Void) {
        if !discarding && !pending.isEmpty { emit(String(decoding: pending, as: UTF8.self)) }
        pending.removeAll(keepingCapacity: true)
        discarding = false
    }
}
final class Capture: @unchecked Sendable { var data = Data() }
/// Confined to the stderr reader queue. Bound main-actor work before scheduling it.
struct ProgressDelivery {
    private var last = -Double.infinity
    private var stage = ""
    mutating func accepts(_ line: String, at now: Double = ProcessInfo.processInfo.systemUptime)
        -> Bool
    {
        guard let row = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any]
        else { return false }
        if row["heartbeat"] as? Bool == true { return true }
        guard let completed = row["completed"] as? Int, let total = row["total"] as? Int else {
            return false
        }
        let next = row["stage"] as? String ?? ""
        guard next != stage || completed >= total || now - last >= 0.25 else { return false }
        stage = next
        last = now
        return true
    }
}
final class Runner: @unchecked Sendable {
    private let lock = NSLock()
    private var current: Process?
    private var cancellationRequested = false
    func resetCancellation() {
        lock.lock()
        cancellationRequested = false
        lock.unlock()
    }
    func cancel() {
        lock.lock()
        cancellationRequested = true
        if let process = current, process.isRunning {
            process.terminate()
            DispatchQueue.global().asyncAfter(deadline: .now() + 2) {
                if process.isRunning {
                    Darwin.kill(-process.processIdentifier, SIGKILL)
                    Darwin.kill(process.processIdentifier, SIGKILL)
                }
            }
        }
        lock.unlock()
    }
    func run(
        executable: URL, arguments: [String], logURL: URL? = nil, preventSleep: Bool = false,
        onProgress: @escaping @Sendable (String) -> Void
    ) -> Outcome {
        let activity =
            preventSleep
            ? ProcessInfo.processInfo.beginActivity(
                options: [.userInitiated, .idleSystemSleepDisabled],
                reason: "Completing the selected local photo analysis") : nil
        defer { if let activity { ProcessInfo.processInfo.endActivity(activity) } }
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        let output = Pipe()
        let errors = Pipe()
        process.standardOutput = output
        process.standardError = errors
        lock.lock()
        guard !cancellationRequested else {
            lock.unlock()
            return Outcome(
                status: 143, stdout: Data(), stderr: "Stopped before starting the next stage.",
                termination: .cancelled)
        }
        current = process
        do {
            try process.run()
            lock.unlock()
        } catch {
            current = nil
            lock.unlock()
            return Outcome(
                status: 1, stdout: Data(), stderr: error.localizedDescription, termination: .launch)
        }
        let group = DispatchGroup()
        let stdout = Capture()
        let stderr = Capture()
        group.enter()
        DispatchQueue.global().async {
            stdout.data = output.fileHandleForReading.readDataToEndOfFile()
            group.leave()
        }
        group.enter()
        DispatchQueue.global().async {
            var lines = ProgressLines()
            var delivery = ProgressDelivery()
            // A fresh engine requires an empty directory until it writes atlas.json.
            // Buffer startup stderr, then open the log after that identity exists.
            var log: FileHandle?
            defer { try? log?.close() }
            while true {
                // Read progress as it arrives, even when the pipe holds less than one buffer.
                let bytes = errors.fileHandleForReading.availableData
                if bytes.isEmpty { break }
                stderr.data.append(bytes)
                if stderr.data.count > 2 * 1024 * 1024 {
                    stderr.data.removeFirst(stderr.data.count - 2 * 1024 * 1024)
                }
                if let log {
                    try? log.write(contentsOf: bytes)
                } else if let logURL,
                    FileManager.default.fileExists(
                        atPath: logURL.deletingLastPathComponent().appendingPathComponent(
                            "atlas.json"
                        ).path)
                {
                    FileManager.default.createFile(
                        atPath: logURL.path, contents: nil, attributes: [.posixPermissions: 0o600])
                    log = try? FileHandle(forWritingTo: logURL)
                    try? log?.write(contentsOf: stderr.data)
                }
                lines.consume(bytes) { line in
                    if delivery.accepts(line) { onProgress(line) }
                }
            }
            lines.finish { line in
                if delivery.accepts(line) { onProgress(line) }
            }
            group.leave()
        }
        process.waitUntilExit()
        // The engine isolates its process group. Retire orphaned workers before
        // draining pipes or restarting after a fatal engine exit.
        if process.terminationStatus != 0 { Darwin.kill(-process.processIdentifier, SIGKILL) }
        group.wait()
        lock.lock()
        current = nil
        lock.unlock()
        return Outcome(
            status: process.terminationStatus, stdout: stdout.data,
            stderr: String(decoding: stderr.data, as: UTF8.self),
            termination: process.terminationReason == .uncaughtSignal ? .signal : .exit)
    }
}
