import Darwin
import Foundation

@main struct CheckEngineClient {
    static func waitForFile(_ url: URL) async throws {
        let deadline = Date().addingTimeInterval(5)
        while !FileManager.default.fileExists(atPath: url.path) {
            precondition(Date() < deadline, "Engine request did not start")
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    static func main() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(
            "atlas-client-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: root) }
        let resources = EngineResources(root: root)
        try FileManager.default.createDirectory(
            at: resources.executable.deletingLastPathComponent(), withIntermediateDirectories: true)
        let script = #"""
            #!/usr/bin/python3
            import os,pathlib,sys,time
            os.setpgrp()
            work=pathlib.Path(sys.argv[2]); command=sys.argv[3]
            (work/(command+'-started')).write_text(str(os.getpid()))
            if command=='fatal':os.kill(os.getpid(),9)
            if command in ('profile','run-pilot'):time.sleep(2)
            if command=='feedback':time.sleep(.2)
            (work/(command+'-finished')).touch()
            print('{}')
            """#
        try script.write(to: resources.executable, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes(
            [.posixPermissions: 0o755], ofItemAtPath: resources.executable.path)
        let client = EngineClient(resources: resources)
        let read = Task { try await client.call(workspace: root, arguments: ["profile"]) }
        let started = root.appendingPathComponent("profile-started")
        try await waitForFile(started)
        let pid = Int32(try String(contentsOf: started, encoding: .utf8))!
        let cancelledAt = Date()
        read.cancel()
        do {
            _ = try await read.value
            preconditionFailure("Cancelled read returned a successful result")
        } catch is CancellationError {} catch { throw error }
        precondition(Date().timeIntervalSince(cancelledAt) < 1, "Cancelled read kept running")
        precondition(kill(pid, 0) == -1 && errno == ESRCH, "Read process survived cancellation")
        precondition(
            !FileManager.default.fileExists(
                atPath: root.appendingPathComponent("profile-finished").path))
        _ = try await client.call(workspace: root, arguments: ["people"])
        // A request cancelled before launch must not start a process at all.
        let beforeStart = Task {
            try? await Task.sleep(for: .seconds(1))
            return try await client.call(workspace: root, arguments: ["inspect"])
        }
        beforeStart.cancel()
        do {
            _ = try await beforeStart.value
            preconditionFailure("A cancelled request was launched")
        } catch is CancellationError {} catch { throw error }
        precondition(
            !FileManager.default.fileExists(
                atPath: root.appendingPathComponent("inspect-started").path))

        // Dismissing a view must not interrupt a durable edit already in progress.
        let edit = Task { try await client.call(workspace: root, arguments: ["feedback"]) }
        try await waitForFile(root.appendingPathComponent("feedback-started"))
        edit.cancel()
        _ = try await edit.value
        precondition(
            FileManager.default.fileExists(
                atPath: root.appendingPathComponent("feedback-finished").path))

        let run = Task { try await client.call(workspace: root, arguments: ["run-pilot"]) }
        try await waitForFile(root.appendingPathComponent("run-pilot-started"))
        client.cancel()
        do {
            _ = try await run.value
            preconditionFailure("Explicit stop did not stop the analysis")
        } catch { precondition(!(error is CancellationError)) }
        precondition(
            !FileManager.default.fileExists(
                atPath: root.appendingPathComponent("run-pilot-finished").path))
        client.resetCancellation()
        _ = try await client.call(workspace: root, arguments: ["discover-context"])
        do {
            _ = try await client.call(workspace: root, arguments: ["fatal"])
            preconditionFailure("Fatal process unexpectedly succeeded")
        } catch let failure as EngineFailure {
            precondition(failure.status == 9 && !failure.localizedDescription.isEmpty)
            precondition(failure.command == "fatal" && failure.termination == .signal)
        }
        let progressOnly = EngineFailure(
            command: "run-pilot", status: 9, termination: .signal,
            diagnostics: #"{"stage":"visual","completed":2,"total":9}"#, log: nil)
        precondition(!progressOnly.localizedDescription.contains("completed"))

        for command in ["profile", "run-pilot"] {
            try FileManager.default.removeItem(
                at: root.appendingPathComponent(command + "-started"))
        }
        let activeRead = Task { try await client.call(workspace: root, arguments: ["profile"]) }
        let activeRun = Task { try await client.call(workspace: root, arguments: ["run-pilot"]) }
        try await waitForFile(root.appendingPathComponent("profile-started"))
        try await waitForFile(root.appendingPathComponent("run-pilot-started"))
        let pids = try ["profile", "run-pilot"].map {
            Int32(
                try String(
                    contentsOf: root.appendingPathComponent($0 + "-started"), encoding: .utf8))!
        }
        await client.shutdown()
        for request in [activeRead, activeRun] {
            do {
                _ = try await request.value
                preconditionFailure("Shutdown left a request running")
            } catch {}
        }
        precondition(
            pids.allSatisfy { kill($0, 0) == -1 && errno == ESRCH },
            "Shutdown did not reap every process")
        do {
            _ = try await client.call(workspace: root, arguments: ["people"])
            preconditionFailure("Shutdown accepted new work")
        } catch let failure as EngineFailure { precondition(failure.termination == .shutdown) }

        var frames = ProgressLines()
        var delivered: [String] = []
        for _ in 0..<1000 {
            frames.consume(Data(repeating: 120, count: 4096)) { delivered.append($0) }
            precondition(frames.bufferedBytes <= ProgressLines.maximumBytes)
        }
        frames.consume(Data("\nvalid\nfinal".utf8)) { delivered.append($0) }
        frames.finish { delivered.append($0) }
        precondition(
            delivered == ["valid", "final"] && frames.bufferedBytes == 0,
            "Oversized stderr framing did not recover at the next newline")
        print(
            "Engine client passed: bounded framing, typed fatal errors, read cancellation, durable edits, stop/reset and shutdown/reaping."
        )
    }
}
