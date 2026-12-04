import CryptoKit
import Darwin
import Foundation

struct ModelManifest: Decodable, Sendable {
    struct File: Decodable, Sendable {
        let bytes: Int64
        let sha256: String
    }
    let repository: String
    let revision: String
    let files: [String: File]
    var totalBytes: Int64 { files.values.reduce(0) { $0 + $1.bytes } }

    init(data: Data) throws {
        self = try JSONDecoder().decode(Self.self, from: data)
        let components = repository.split(separator: "/", omittingEmptySubsequences: false)
        let safe: (String) -> Bool = {
            !$0.isEmpty && $0 != "." && $0 != ".."
                && $0.allSatisfy {
                    $0.isASCII && ($0.isLetter || $0.isNumber || "-_.".contains($0))
                }
        }
        guard components.count == 2, components.allSatisfy({ safe(String($0)) }),
            revision.count == 40, revision.allSatisfy({ $0.isHexDigit && $0.isASCII }),
            !files.isEmpty, files["config.json"] != nil,
            files.allSatisfy({ name, file in
                safe(name) && !name.hasPrefix(".") && !name.hasSuffix(".part")
                    && file.bytes > 0 && file.bytes <= 100_000_000_000
                    && file.sha256.count == 64
                    && file.sha256.allSatisfy { $0.isHexDigit && $0.isASCII }
            }), files.count <= 100
        else {
            throw ModelInstallError.message(
                "The bundled model manifest is invalid. Reinstall Library Atlas.")
        }
    }
}

enum ModelInstallError: Error, LocalizedError {
    case message(String)
    var errorDescription: String? {
        if case .message(let text) = self { return text }
        return nil
    }
}

enum ModelInstallProgress: Sendable {
    case downloading(completed: Int64, total: Int64)
    case verifying(file: Int, total: Int)
}

/// Held across suspension points, including hashing and network requests.
final class ModelInstallLock {
    private let descriptor: Int32
    init(at url: URL) throws {
        descriptor = Darwin.open(url.path, O_CREAT | O_RDWR | O_NOFOLLOW, 0o600)
        guard descriptor >= 0 else {
            throw ModelInstallError.message(
                "Cannot write to the model folder. Check its permissions and available storage.")
        }
        guard flock(descriptor, LOCK_EX | LOCK_NB) == 0 else {
            Darwin.close(descriptor)
            throw ModelInstallError.message(
                "Another Library Atlas window is preparing this model. Wait for it to finish, then retry."
            )
        }
    }
    deinit {
        flock(descriptor, LOCK_UN)
        Darwin.close(descriptor)
    }
}

struct ModelInstaller: Sendable {
    let manifest: ModelManifest
    let root: URL
    let overrideDirectory: URL?
    let downloadRoot: URL
    let reserveBytes: Int64
    let configuration: @Sendable () -> URLSessionConfiguration

    init(
        manifest: ModelManifest, root: URL, overrideDirectory: URL? = nil,
        downloadRoot: URL? = nil, reserveBytes: Int64 = 512 * 1024 * 1024,
        configuration: @escaping @Sendable () -> URLSessionConfiguration = { .ephemeral }
    ) {
        self.manifest = manifest
        self.root = root
        self.overrideDirectory = overrideDirectory
        self.downloadRoot =
            downloadRoot ?? URL(
                string:
                    "https://huggingface.co/\(manifest.repository)/resolve/\(manifest.revision)/")!
        self.reserveBytes = reserveBytes
        self.configuration = configuration
    }

    var directory: URL { root.appendingPathComponent(manifest.revision, isDirectory: true) }
    var staging: URL {
        root.appendingPathComponent(".\(manifest.revision).partial", isDirectory: true)
    }
    var lockURL: URL { root.appendingPathComponent(".\(manifest.revision).lock") }

    static func verified(_ url: URL, as expected: ModelManifest.File) throws -> Bool {
        try Task.checkCancellation()
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: url.path),
            (attributes[.size] as? NSNumber)?.int64Value == expected.bytes,
            attributes[.type] as? FileAttributeType == .typeRegular
        else { return false }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hash = SHA256()
        while let data = try handle.read(upToCount: 1024 * 1024), !data.isEmpty {
            try Task.checkCancellation()
            hash.update(data: data)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined()
            == expected.sha256.lowercased()
    }

    /// Returns nil when a download is needed. Check mode never downloads or repairs files.
    func prepare(download: Bool, progress: @escaping @Sendable (ModelInstallProgress) async -> Void)
        async throws -> URL?
    {
        let manager = FileManager.default
        let names = manifest.files.keys.sorted()
        if let overrideDirectory {
            try checkDirectory(overrideDirectory, override: true)
            for (index, name) in names.enumerated() {
                await progress(.verifying(file: index + 1, total: names.count))
                guard
                    try Self.verified(
                        overrideDirectory.appendingPathComponent(name), as: manifest.files[name]!)
                else {
                    throw ModelInstallError.message(
                        "ATLAS_MODEL_DIR does not contain the required model: \(name) is missing or damaged. Correct that development override or unset it to use automatic setup."
                    )
                }
            }
            return overrideDirectory
        }
        try manager.createDirectory(
            at: root, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try Self.requireDirectory(root)
        let lock = try ModelInstallLock(at: lockURL)
        defer { withExtendedLifetime(lock) {} }
        try checkDirectory(directory)
        var valid = Set<String>()
        for (index, name) in names.enumerated() {
            await progress(.verifying(file: index + 1, total: names.count))
            if try Self.verified(directory.appendingPathComponent(name), as: manifest.files[name]!)
            {
                valid.insert(name)
            }
        }
        if valid.count == names.count { return directory }
        guard download else { return nil }
        try manager.createDirectory(
            at: staging, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        try checkDirectory(staging, partials: true)
        // Reuse intact files from an incomplete installation without a second full copy.
        for name in valid {
            let target = staging.appendingPathComponent(name)
            if manager.fileExists(atPath: target.path) { try manager.removeItem(at: target) }
            try manager.moveItem(at: directory.appendingPathComponent(name), to: target)
        }
        var complete = Set<String>()
        var remaining: Int64 = 0
        for name in names {
            let expected = manifest.files[name]!
            let target = staging.appendingPathComponent(name)
            let partial = staging.appendingPathComponent(name + ".part")
            if try Self.verified(target, as: expected) {
                complete.insert(name)
                if manager.fileExists(atPath: partial.path) { try manager.removeItem(at: partial) }
                continue
            }
            if manager.fileExists(atPath: target.path) { try manager.removeItem(at: target) }
            let count = try Self.partialSize(partial)
            var invalid = count > expected.bytes
            if count == expected.bytes { invalid = try !Self.verified(partial, as: expected) }
            if invalid {
                try manager.removeItem(at: partial)
            }
            remaining += expected.bytes - (try Self.partialSize(partial))
        }
        let available =
            try manager.attributesOfFileSystem(forPath: root.path)[.systemFreeSize] as? NSNumber
        guard let available, available.int64Value >= remaining + reserveBytes else {
            let needed = ByteCountFormatter.string(
                fromByteCount: remaining + reserveBytes, countStyle: .file)
            throw ModelInstallError.message(
                "Free at least \(needed) in the model folder’s disk, then retry. Existing downloads are saved."
            )
        }
        var finishedBytes = complete.reduce(Int64(0)) { $0 + manifest.files[$1]!.bytes }
        for (index, name) in names.enumerated() where !complete.contains(name) {
            try Task.checkCancellation()
            let expected = manifest.files[name]!
            let partial = staging.appendingPathComponent(name + ".part")
            let offset = try Self.partialSize(partial)
            if offset < expected.bytes {
                let alreadyFinished = finishedBytes
                let total = manifest.totalBytes
                let transfer = ModelTransfer(
                    url: downloadRoot.appendingPathComponent(name), destination: partial,
                    offset: offset, expected: expected.bytes, configuration: configuration()
                ) { bytes in
                    Task {
                        await progress(
                            .downloading(completed: alreadyFinished + bytes, total: total))
                    }
                }
                try await transfer.run()
            }
            await progress(.verifying(file: index + 1, total: names.count))
            guard try Self.verified(partial, as: expected) else {
                try manager.removeItem(at: partial)
                throw ModelInstallError.message(
                    "The download of \(name) failed its integrity check. Retry to download that file again; other files are saved."
                )
            }
            try manager.moveItem(at: partial, to: staging.appendingPathComponent(name))
            finishedBytes += expected.bytes
        }
        try Task.checkCancellation()
        try checkDirectory(staging)
        // The final directory appears only after every required file verifies.
        let backup = root.appendingPathComponent(
            ".\(manifest.revision).replaced-\(UUID().uuidString)")
        let replacing = manager.fileExists(atPath: directory.path)
        if replacing { try manager.moveItem(at: directory, to: backup) }
        do { try manager.moveItem(at: staging, to: directory) } catch {
            if replacing { try? manager.moveItem(at: backup, to: directory) }
            throw error
        }
        if replacing { try? manager.removeItem(at: backup) }
        return directory
    }

    private static func requireDirectory(_ url: URL) throws {
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        guard attributes[.type] as? FileAttributeType == .typeDirectory else {
            throw ModelInstallError.message(
                "The model folder must be an ordinary directory, not a link or file: \(url.path)")
        }
    }

    private func checkDirectory(_ url: URL, partials: Bool = false, override: Bool = false) throws {
        guard FileManager.default.fileExists(atPath: url.path) else { return }
        try Self.requireDirectory(url)
        for entry in try FileManager.default.contentsOfDirectory(
            at: url, includingPropertiesForKeys: nil)
        {
            let name = entry.lastPathComponent
            if name.hasPrefix(".") { continue }
            let attributes = try FileManager.default.attributesOfItem(atPath: entry.path)
            let regular = attributes[.type] as? FileAttributeType == .typeRegular
            let pinned =
                manifest.files[name] != nil
                || (partials && name.hasSuffix(".part")
                    && manifest.files[String(name.dropLast(5))] != nil)
            // Readmes/licenses may accompany a development model; unpinned runtime inputs may not.
            let harmlessExtra =
                override
                && !["json", "txt", "model", "safetensors", "jinja"].contains(entry.pathExtension)
            guard regular && (pinned || harmlessExtra) else {
                throw ModelInstallError.message(
                    "The model folder contains an unrecognized file or link: \(name). Move it out of \(url.path) and retry, or use a clean model folder."
                )
            }
        }
    }

    private static func partialSize(_ url: URL) throws -> Int64 {
        guard FileManager.default.fileExists(atPath: url.path) else { return 0 }
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        guard attributes[.type] as? FileAttributeType == .typeRegular else {
            throw ModelInstallError.message(
                "The model download folder contains an unexpected link or directory. Choose an ordinary writable model folder."
            )
        }
        return (attributes[.size] as? NSNumber)?.int64Value ?? 0
    }
}

/// URLSession delivers bounded chunks on one serial delegate queue. No weight file is buffered in RAM.
private final class ModelTransfer: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private let url: URL
    private let destination: URL
    private let offset: Int64
    private let expected: Int64
    private let configuration: URLSessionConfiguration
    private let progress: @Sendable (Int64) -> Void
    private let lock = NSLock()
    private var cancelled = false
    private var continuation: CheckedContinuation<Void, Error>?
    private var session: URLSession?
    private var task: URLSessionDataTask?
    // Remaining properties are confined to the delegate queue.
    private var output: FileHandle?
    private var written: Int64 = 0
    private var failure: Error?
    private var lastProgress = -Double.infinity

    init(
        url: URL, destination: URL, offset: Int64, expected: Int64,
        configuration: URLSessionConfiguration, progress: @escaping @Sendable (Int64) -> Void
    ) {
        self.url = url
        self.destination = destination
        self.offset = offset
        self.expected = expected
        self.configuration = configuration
        self.progress = progress
    }

    func run() async throws {
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation {
                (continuation: CheckedContinuation<Void, Error>) in
                lock.lock()
                guard !cancelled else {
                    lock.unlock()
                    continuation.resume(throwing: CancellationError())
                    return
                }
                self.continuation = continuation
                let queue = OperationQueue()
                queue.maxConcurrentOperationCount = 1
                configuration.requestCachePolicy = .reloadIgnoringLocalCacheData
                configuration.timeoutIntervalForRequest = 60
                configuration.timeoutIntervalForResource = 7 * 24 * 60 * 60
                let session = URLSession(
                    configuration: configuration, delegate: self, delegateQueue: queue)
                var request = URLRequest(url: url)
                request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
                if offset > 0 { request.setValue("bytes=\(offset)-", forHTTPHeaderField: "Range") }
                let task = session.dataTask(with: request)
                self.session = session
                self.task = task
                lock.unlock()
                task.resume()
            }
        } onCancel: {
            self.lock.lock()
            self.cancelled = true
            let task = self.task
            self.lock.unlock()
            task?.cancel()
        }
    }

    func urlSession(
        _ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
        completionHandler: @escaping (URLSession.ResponseDisposition) -> Void
    ) {
        do {
            guard let response = response as? HTTPURLResponse else {
                throw ModelInstallError.message(
                    "The model server returned an invalid response. Retry when your connection is available."
                )
            }
            switch response.statusCode {
            case 200:
                written = 0  // A server may ignore Range. Restart, never append the full file.
            case 206:
                let range = response.value(forHTTPHeaderField: "Content-Range") ?? ""
                let parts = range.replacingOccurrences(of: "bytes ", with: "").split(
                    whereSeparator: { $0 == "-" || $0 == "/" }).compactMap { Int64($0) }
                guard range.hasPrefix("bytes "), parts.count == 3,
                    parts[0] == offset, parts[1] == expected - 1, parts[2] == expected
                else {
                    throw ModelInstallError.message(
                        "The model server returned an inconsistent download range. Retry later.")
                }
                written = offset
            default:
                throw ModelInstallError.message(
                    "The model download server returned HTTP \(response.statusCode). Check your connection and retry."
                )
            }
            guard
                response.expectedContentLength < 0
                    || response.expectedContentLength == expected - written
            else {
                throw ModelInstallError.message(
                    "The model download has an unexpected size. Retry later.")
            }
            if !FileManager.default.fileExists(atPath: destination.path) {
                guard
                    FileManager.default.createFile(
                        atPath: destination.path, contents: nil,
                        attributes: [.posixPermissions: 0o600])
                else {
                    throw ModelInstallError.message(
                        "Cannot create the model download. Check free space and folder permissions."
                    )
                }
            }
            output = try FileHandle(forWritingTo: destination)
            try output!.truncate(atOffset: UInt64(written))
            try output!.seek(toOffset: UInt64(written))
            progress(written)
            completionHandler(.allow)
        } catch {
            failure = error
            completionHandler(.cancel)
        }
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard failure == nil else { return }
        do {
            guard let output, Int64(data.count) <= expected - written else {
                throw ModelInstallError.message(
                    "The model download exceeded its expected size. Retry later.")
            }
            try output.write(contentsOf: data)
            written += Int64(data.count)
            let now = ProcessInfo.processInfo.systemUptime
            if written == expected || now - lastProgress >= 0.2 {
                lastProgress = now
                progress(written)
            }
        } catch {
            failure = error
            dataTask.cancel()
        }
    }

    func urlSession(
        _ session: URLSession, task: URLSessionTask,
        willPerformHTTPRedirection response: HTTPURLResponse,
        newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void
    ) {
        guard url.scheme != "https" || request.url?.scheme == "https" else {
            failure = ModelInstallError.message(
                "The model server redirected to an insecure connection. Retry later.")
            completionHandler(nil)
            return
        }
        completionHandler(request)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?)
    {
        do {
            try output?.synchronize()
            try output?.close()
        } catch { if failure == nil { failure = error } }
        output = nil
        lock.lock()
        let continuation = self.continuation
        self.continuation = nil
        let cancelled = self.cancelled
        self.task = nil
        self.session = nil
        lock.unlock()
        session.finishTasksAndInvalidate()
        if cancelled {
            continuation?.resume(throwing: CancellationError())
        } else if let error = failure ?? error {
            continuation?.resume(throwing: error)
        } else if written != expected {
            continuation?.resume(
                throwing: ModelInstallError.message(
                    "The download stopped before the file was complete. Retry to continue from the saved bytes."
                ))
        } else {
            continuation?.resume()
        }
    }
}
