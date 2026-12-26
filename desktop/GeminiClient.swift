import Foundation

/// Google's answer to one request: the HTTP status and the body. Only Google, or this
/// Mac in tests, ever receives the key.
protocol GeminiTransport: Sendable {
    func send(_ request: URLRequest) async throws -> (Data, Int)
}

/// Why a request to Google did not work, in words the owner can act on.
enum GeminiProblem: Error, Equatable, LocalizedError {
    case wrongKey
    case noBilling
    case noCredit
    case notAllowed
    case tooManyRequests
    case blocked
    case gone
    case noConnection
    case googleTrouble(Int)
    case refused(Int, String)
    case unreadable

    var errorDescription: String? {
        switch self {
        case .wrongKey:
            "Google did not accept this key. Check it was copied whole; a new key can take a "
                + "minute to start working."
        case .noBilling:
            "This key's Google project has no billing, and this model has no free use. Turn on "
                + "billing for the project in Google AI Studio, then try again."
        case .noCredit:
            "The prepaid credit on this Google billing account has run out."
        case .notAllowed:
            "This key is not allowed to use this model. Its project may be restricted."
        case .tooManyRequests:
            "Google says too many requests. Wait a few minutes and try again."
        case .blocked:
            "Google returned no text, which usually means the request was blocked."
        case .gone:
            "Google no longer has this job."
        case .noConnection:
            "Could not reach Google. Check the internet connection."
        case .googleTrouble(let status):
            "Google had a problem (\(status)). Try again later."
        case .refused(let status, let message):
            "Google refused the request (\(status)): \(message)"
        case .unreadable:
            "Google's reply could not be read."
        }
    }

    /// Worth asking again in a moment while watching a job: the connection, Google's own
    /// trouble or rate limit, a reply cut short, or a redirect, which is never followed.
    var passing: Bool {
        switch self {
        case .noConnection, .googleTrouble, .tooManyRequests, .unreadable: true
        case .refused(let status, _): (300..<400).contains(status)
        default: false
        }
    }

    /// From an error reply. `message` never holds the key: Google does not echo it, and
    /// it is removed anyway before this is called.
    static func from(status: Int, code: String, message: String) -> GeminiProblem {
        let text = (code + " " + message).lowercased()
        switch status {
        case 401: return .wrongKey
        case 400 where text.contains("api key") || text.contains("api_key_invalid"):
            return .wrongKey
        case 400 where text.contains("billing"): return .noBilling
        case 402: return .noCredit
        case 403 where text.contains("billing"): return .noBilling
        case 403: return .notAllowed
        // A free key asking for a paid-only model is told its free quota is zero.
        case 429
        where text.contains("free_tier") || text.contains("free tier")
            || text.contains("limit: 0"):
            return .noBilling
        case 429: return .tooManyRequests
        case 404: return .gone
        case 500...599: return .googleTrouble(status)
        default: return .refused(status, String(message.prefix(300)))
        }
    }
}

/// One job's state as Google reports it.
struct GeminiInteraction: Sendable, Equatable {
    /// "in_progress", "completed", "incomplete", "failed", "cancelled", ...
    var status: String
    /// The report: the last run of model output, which thinking may split.
    var text: String
    var sources: [Source]
    /// Google Maps places the text cites, as Google names them ("… - Google Maps").
    var places: [Source]
    var searches: [String]
    var usage: Usage?
    var raw: Data

    struct Source: Sendable, Equatable {
        var title: String
        var url: String
    }
    struct Usage: Sendable, Equatable {
        var input = 0
        var cached = 0
        var output = 0
        var thought = 0
        var toolUse = 0
        var searches = 0
        /// Dollars, estimated from Google's token counts, with every search charged: the
        /// free searches a Google project gets each month are not taken off.
        var cost: Double {
            let fresh = Double(max(0, input - cached) + toolUse)
            let written = Double(output + thought)
            return (fresh * 4.0 + Double(cached) * 0.2 + written * 20.0) / 1_000_000
                + Double(searches) * 0.014
        }
    }

    var finished: Bool { status != "in_progress" }
    var usable: Bool {
        (status == "completed" || status == "incomplete")
            && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    init(json: Data) throws {
        guard let reply = try? JSONSerialization.jsonObject(with: json) as? [String: Any]
        else { throw GeminiProblem.unreadable }
        status = reply["status"] as? String ?? ""
        raw = json
        let steps = reply["steps"] as? [[String: Any]] ?? []
        var parts: [String] = []
        var notes: [[String: Any]] = []
        for step in steps.reversed() {
            let kind = step["type"] as? String
            if kind == "thought" { continue }
            if kind != "model_output" {
                if !parts.isEmpty { break }
                continue
            }
            let content = (step["content"] as? [[String: Any]] ?? []).filter {
                $0["type"] as? String == "text"
            }
            parts.insert(content.map { $0["text"] as? String ?? "" }.joined(), at: 0)
            notes.insert(
                contentsOf: content.flatMap { $0["annotations"] as? [[String: Any]] ?? [] }, at: 0)
        }
        text = parts.joined()
        var seen = Set<String>()
        sources = notes.compactMap { note in
            guard note["type"] as? String == "url_citation", let url = note["url"] as? String,
                seen.insert(url).inserted
            else { return nil }
            return Source(title: note["title"] as? String ?? "untitled", url: url)
        }
        places = notes.compactMap { note in
            guard note["type"] as? String == "place_citation", let url = note["url"] as? String,
                seen.insert(url).inserted
            else { return nil }
            return Source(title: note["name"] as? String ?? "Google Maps", url: url)
        }
        searches = steps.flatMap { step -> [String] in
            let arguments = step["arguments"] as? [String: Any] ?? [:]
            switch step["type"] as? String {
            case "google_search_call": return arguments["queries"] as? [String] ?? []
            case "url_context_call": return arguments["urls"] as? [String] ?? []
            default: return []
            }
        }
        if let numbers = reply["usage"] as? [String: Any] {
            let n = { (name: String) in (numbers[name] as? NSNumber)?.intValue ?? 0 }
            let tools = numbers["grounding_tool_count"] as? [[String: Any]] ?? []
            usage = Usage(
                input: n("total_input_tokens"), cached: n("total_cached_tokens"),
                output: n("total_output_tokens"), thought: n("total_thought_tokens"),
                toolUse: n("total_tool_use_tokens"),
                searches: tools.reduce(0) { $0 + (($1["count"] as? NSNumber)?.intValue ?? 0) })
        }
    }
}

/// The shape of a Gemini key. The app keeps the key in memory only and sends it only to
/// Google, in a request header: never to the engine, a log, a file or the Keychain.
enum GeminiKey {
    struct NotLikeAKey: LocalizedError {
        var errorDescription: String? {
            "That does not look like a Gemini key. Nothing was sent."
        }
    }

    /// Keys are letters, digits and a few marks; anything else is a pasting mistake.
    static func check(_ key: String) throws -> String {
        let key = key.trimmingCharacters(in: .whitespacesAndNewlines)
        let allowed = CharacterSet.alphanumerics.union(.init(charactersIn: "._-"))
        guard (20...400).contains(key.count), key.unicodeScalars.allSatisfy(allowed.contains),
            key.allSatisfy(\.isASCII)
        else { throw NotLikeAKey() }
        return key
    }
}

/// Google's Interactions API: key check, start, poll, cancel and delete.
struct GeminiClient: Sendable {
    static let google = URL(string: "https://generativelanguage.googleapis.com/v1beta")!
    static let model = "gemini-4-carbon"
    let base: URL
    let transport: any GeminiTransport

    /// Only Google, or 127.0.0.1 in tests, may receive the key.
    init(base: URL = GeminiClient.google, transport: any GeminiTransport = URLSessionTransport()) {
        precondition(
            base == GeminiClient.google || base.host == "127.0.0.1",
            "The Gemini key may only go to Google")
        self.base = base
        self.transport = transport
    }

    /// A tiny request with no personal data: does the key work for this paid-only model?
    func checkKey(_ key: String) async throws {
        _ = try await call(
            key, "POST", "/interactions",
            body: [
                "model": GeminiClient.model, "input": "Reply with the single word: ready",
                "store": false, "generation_config": ["thinking_level": "low"],
            ])
    }

    /// Starts a background job that Google keeps until it is deleted. Returns its number.
    func start(_ key: String, body: [String: Any]) async throws -> String {
        var body = body
        body["background"] = true
        body["store"] = true
        let reply = try await call(key, "POST", "/interactions", body: body)
        guard let object = try? JSONSerialization.jsonObject(with: reply) as? [String: Any],
            let id = object["id"] as? String, !id.isEmpty
        else { throw GeminiProblem.unreadable }
        return id
    }

    func poll(_ key: String, id: String) async throws -> GeminiInteraction {
        try GeminiInteraction(json: try await call(key, "GET", "/interactions/\(escape(id))"))
    }

    func cancel(_ key: String, id: String) async throws {
        _ = try await call(key, "POST", "/interactions/\(escape(id))/cancel", body: [:])
    }

    /// Deleting a job Google no longer has counts as done.
    func delete(_ key: String, id: String) async throws {
        do {
            _ = try await call(key, "DELETE", "/interactions/\(escape(id))")
        } catch GeminiProblem.gone {}
    }

    private func escape(_ id: String) -> String {
        id.addingPercentEncoding(
            withAllowedCharacters: .alphanumerics.union(.init(charactersIn: "-_.")))
            ?? id
    }

    private func call(_ key: String, _ method: String, _ path: String, body: [String: Any]? = nil)
        async throws -> Data
    {
        var request = URLRequest(url: URL(string: base.absoluteString + path)!)
        request.httpMethod = method
        request.timeoutInterval = method == "POST" && path == "/interactions" ? 180 : 60
        request.setValue(key, forHTTPHeaderField: "x-goog-api-key")
        request.setValue("2026-05-20", forHTTPHeaderField: "Api-Revision")
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        if let body { request.httpBody = try JSONSerialization.data(withJSONObject: body) }
        let data: Data
        let status: Int
        do {
            (data, status) = try await transport.send(request)
        } catch is CancellationError {
            throw CancellationError()
        } catch let error as URLError where error.code == .cancelled {
            // The owner's Stop, not a lost connection.
            throw CancellationError()
        } catch let problem as GeminiProblem {
            throw problem
        } catch {
            throw GeminiProblem.noConnection
        }
        guard (200..<300).contains(status) else {
            var code = "http_\(status)"
            // The key is removed before anything is cut short, so no part of it is kept.
            var message = String(decoding: data, as: UTF8.self)
            if let object = try? JSONSerialization.jsonObject(with: data) {
                let detail =
                    ((object as? [[String: Any]])?.first ?? object as? [String: Any])?["error"]
                    as? [String: Any]
                if let detail {
                    code = "\(detail["status"] ?? detail["code"] ?? code)"
                    message = detail["message"] as? String ?? ""
                }
            }
            throw GeminiProblem.from(
                status: status, code: code,
                message: String(message.replacingOccurrences(of: key, with: "[key]").prefix(300)))
        }
        return data
    }
}

/// An ephemeral session: no cookies, no cache, and no redirects, so the key header can
/// never follow a redirect to another host.
struct URLSessionTransport: GeminiTransport {
    private final class NoRedirect: NSObject, URLSessionTaskDelegate {
        func urlSession(
            _ session: URLSession, task: URLSessionTask,
            willPerformHTTPRedirection response: HTTPURLResponse,
            newRequest request: URLRequest
        ) async -> URLRequest? { nil }
    }
    private let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.urlCache = nil
        configuration.httpShouldSetCookies = false
        return URLSession(configuration: configuration, delegate: NoRedirect(), delegateQueue: nil)
    }()

    func send(_ request: URLRequest) async throws -> (Data, Int) {
        let (data, response) = try await session.data(for: request)
        return (data, (response as? HTTPURLResponse)?.statusCode ?? 0)
    }
}
