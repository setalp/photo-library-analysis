import Foundation

// A made-up finished run for the cloud dossier screens and checks: a fake engine, fake
// Googles, fake clocks and a key store on this Mac. Every name and value here is invented.

enum Fixture {
    static let key = "fake-key-for-flow-checks-0123456789"
    static let owner = "Corvane Vantoskey"

    static let pack = """
        # Evidence pack about Corvane Vantoskey

        ## People
        - Corvane Vantoskey: the owner, pictured on 310 days
        - Ottilie Brack: a colleague, pictured on 64 days
        - Maelis Quorndon: a friend, pictured on 41 days
        - Pim Brack: possibly under 18, researched lightly, pictured on 9 days

        ## Labels
        - BANK-01: bank account, on a statement photographed in 2021

        ## Places
        ### S001 · home · near Lisbon
        From 2019 to 2024, 812 photos on 290 days, evenings.
        Clues: "Rua das Flores" street sign.
        ### S002 · place · near Porto
        5 photos on 2 days.
        Clues: "Cafe Lumen" receipt.

        """

    static let instructions = "You are an investigator writing a background file.\n"

    static let send = instructions + "EVIDENCE\n" + pack

    static let statementsPrompt = "Write 100 statements about the owner.\n"

    static let dossier = """
        # Background file: Corvane Vantoskey

        ## Summary
        Corvane Vantoskey is a designer who has lived **near Lisbon** since 2019 (known). \
        Their closest friend appears to be Maelis Quorndon, in photos on 41 days (likely). \
        A bank statement, BANK-01, was photographed in 2021. A [city guide](https://example.org/lisbon) \
        lists the street; an [unlisted page](https://unlisted.example/x) and a \
        [script link](javascript:alert(1)) must not open.

        ## Phases of life
        1. 2015 to 2018: studying in Porto (likely).
        2. 2019 onwards: working near Lisbon (known).

        ## People and how they connect
        - Ottilie Brack: a colleague; a public profile lists the same studio.
        - Maelis Quorndon: a close friend.
        - Pim Brack: a younger relative seen at family meals.

        ## Habits and interests
        Weekend walks by the river, coffee at the same café, and film photography.

        ## What is uncertain
        Whether S002 was a one-off visit or a regular stop.
        """

    static let suggestion = """
        <style>.chip{display:inline-block;border:1px solid #ccc;border-radius:16px;\
        padding:4px 10px;margin:2px;font:13px sans-serif}</style>\
        <div class="chip"><a href="https://www.google.com/search?q=studio+lisbon">studio \
        lisbon</a></div><div class="chip"><a href="https://www.google.com/search?q=rua+das+\
        flores">rua das flores</a></div>
        """

    /// Statements that pass every rule, with distinct words so none repeats another.
    static func statement(_ i: Int, topic: String = "habit") -> [String: Any] {
        [
            "text": "You statement\(i) about item\(i) and detail\(i).", "topic": topic,
            "type": i % 3 == 0 ? "surprising" : (i % 2 == 0 ? "inferred" : "direct"),
            "confidence": "high", "people": [String](), "why": "Reason number \(i).",
        ]
    }

    static func statements(_ rows: [[String: Any]]) -> String {
        String(
            decoding: try! JSONSerialization.data(withJSONObject: ["statements": rows]),
            as: UTF8.self)
    }

    /// 98 statements unless asked otherwise: one hedged and one with an exact day, so 96
    /// pass.
    static func firstStatements(_ count: Int = 98) -> String {
        var rows = (1...count).map { statement($0, topic: $0 % 10 == 0 ? "travel" : "habit") }
        rows[2]["text"] = "You probably prefer tea to coffee every morning."
        rows[9]["text"] = "You moved into the flat near the river on 3 March."
        return statements(rows)
    }
    static var replacementStatements: String {
        statements((201...205).map { statement($0, topic: "preference") })
    }
}

/// The engine's cloud command, made up: the pack files and the legend.
final class FakeCloudEngine: EngineCalling, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [[String]] = []
    /// The web research requests it writes: none unless a check asks for them.
    var research: [[String: Any]] = []
    var calls: [[String]] { lock.withLock { log } }

    func resetCancellation() {}
    func cancel() {}
    func shutdown() async {}

    func call(workspace: URL, arguments: [String], onProgress: @escaping @Sendable (String) -> Void)
        async throws -> Data
    {
        lock.withLock { log.append(arguments) }
        // As the engine client does for these reads: a closed window stops them.
        try Task.checkCancellation()
        func value(_ flag: String) -> String? {
            arguments.firstIndex(of: flag).map { arguments[$0 + 1] }
        }
        guard arguments.first == "cloud-pack" else { throw CocoaError(.featureUnsupported) }
        let choices =
            try JSONSerialization.jsonObject(
                with: Data(contentsOf: URL(fileURLWithPath: value("--choices")!)))
            as! [String: Any]
        precondition(
            Set(choices.keys) == ["today"] && choices["today"] is String,
            "The engine reads only today's date, and refuses unknown fields")
        precondition(value("--people") == nil, "The engine writes no people list")
        let write = { (flag: String, text: String) in
            try writePrivately(Data(text.utf8), to: URL(fileURLWithPath: value(flag)!))
        }
        let json = { (object: [String: Any]) in
            String(decoding: try JSONSerialization.data(withJSONObject: object), as: UTF8.self)
        }
        try write("--out", Fixture.pack)
        try write("--send", Fixture.send)
        try write("--statements", Fixture.statementsPrompt)
        try write("--buildings", json(["version": "cloud-pack-v1", "spots": Self.buildings]))
        try write("--research", json(["version": "cloud-pack-v1", "people": research]))
        let spots: [[String: Any]] = [
            [
                "id": "S001", "kind": "home", "town": "Lisbon",
                "local": "Rua das Flores building",
            ],
            ["id": "S002", "kind": "place", "town": "Porto", "local": "Cafe Lumen"],
        ]
        let legend: [String: Any] = [
            "version": "cloud-pack-v1", "spots": spots,
            "values": [
                "BANK-01": [
                    "value": "PT50 0002 0123 1234 5678 9015 4",
                    "description": "bank account, on a statement photographed in 2021",
                ]
            ],
            "people": [
                ["label": "Corvane Vantoskey", "name": "Corvane Vantoskey", "owner": true]
            ],
        ]
        try write("--legend", json(legend))
        return Data(#"{"version":"cloud-pack-v1","characters":900}"#.utf8)
    }

    /// The owner's own request, which comes first.
    static let owner: [String: Any] = [
        "id": "R00", "name": "Ada Quillfeather", "owner": true,
        "input": "Research R00: Ada Quillfeather, 2019-2024",
    ]

    /// Two people to research, for the checks that ask for them.
    static let people: [[String: Any]] = [
        ["id": "R01", "name": "Rina Ferreira", "input": "Research R01: Rina Ferreira, 2019-2024"],
        ["id": "R02", "name": "Samuel Okafor", "input": "Research R02: Samuel Okafor, 2021"],
    ]

    /// The same two, each with a second look for once a page about them is found.
    static let peopleTwice = people.map { person in
        person.merging(["more": "Research \(person["id"]!) again: jobs"]) { $1 }
    }

    /// One Google Maps request per home and workplace.
    static let buildings: [[String: Any]] = [
        [
            "spot": "S001", "kind": "home", "latitude": 38.71234, "longitude": -9.13901,
            "input": "S001 is the owner's home from 2019-05-10 to 2024-02-01. Which building?",
        ],
        [
            "spot": "S004", "kind": "workplace", "latitude": 38.70011, "longitude": -9.17002,
            "input": "S004 is the owner's workplace from 2020-01-06 to 2024-01-30. Which building?",
        ],
    ]
}

/// Google's Interactions API, made up. Records every request.
final class FakeCloudGoogle: GeminiTransport, @unchecked Sendable {
    struct Request {
        var method: String
        var path: String
        var body: [String: Any]
    }
    private let lock = NSLock()
    private var log: [Request] = []
    private var kinds: [String: String] = [:]
    private var spots: [String: String] = [:]
    private var cancelled = Set<String>()
    private var deleted = Set<String>()
    private var created = 0
    /// Jobs stay "in_progress" while this is set: the app can quit in the middle. Google
    /// Maps requests are held by `holdBuildings` instead.
    var hold = false
    var holdBuildings = false
    /// Research requests stay "in_progress" while this is set.
    var holdResearch = false
    /// Spots whose Google Maps request fails.
    var failSpots = Set<String>()
    /// Research requests that find no page about the person.
    var noPageSpots: Set<String> = []
    /// Spots whose start request is lost on the way, so no job number comes back.
    var loseSpots = Set<String>()
    var deletedJobs: Set<String> { lock.withLock { deleted } }
    var blockDossier = false
    /// The dossier ends at Google without a result.
    var failDossier = false
    /// How many statements the first statements reply holds.
    var firstCount = 98
    /// Both statements replies come back as an empty list.
    var emptyStatements = false

    var requests: [Request] { lock.withLock { log } }
    func started(_ kind: String) -> [Request] {
        requests.filter {
            $0.method == "POST" && $0.path == "/interactions" && $0.body["background"] != nil
                && Self.kind($0.body) == kind
        }
    }

    /// While held, each new job's start request waits for `releaseStarts`, so Stop can come
    /// in the middle.
    private var holdingStarts = false
    private var heldStarts: [CheckedContinuation<Void, Never>] = []
    var startsWaiting: Int { lock.withLock { heldStarts.count } }
    func holdStarts() { lock.withLock { holdingStarts = true } }
    func releaseStarts() {
        let held = lock.withLock {
            holdingStarts = false
            defer { heldStarts = [] }
            return heldStarts
        }
        for start in held { start.resume() }
    }

    func send(_ request: URLRequest) async throws -> (Data, Int) {
        // As URLSession does: a cancelled task's request never leaves.
        if Task.isCancelled { throw URLError(.cancelled) }
        if request.httpMethod == "POST", request.url!.path.hasSuffix("/interactions") {
            await withCheckedContinuation { (start: CheckedContinuation<Void, Never>) in
                let held = lock.withLock {
                    if holdingStarts { heldStarts.append(start) }
                    return holdingStarts
                }
                if !held { start.resume() }
            }
            let body =
                request.httpBody.flatMap { try? JSONSerialization.jsonObject(with: $0) }
                as? [String: Any] ?? [:]
            if lock.withLock({ loseSpots.contains(Self.spot(body)) }) {
                throw URLError(.notConnectedToInternet)
            }
        }
        return try lock.withLock { try handle(request) }
    }

    /// The spot a building or research request is about, else "".
    static func spot(_ body: [String: Any]) -> String {
        let input = body["input"] as? String ?? ""
        switch kind(body) {
        case "building": return String(input.prefix { $0 != " " })
        case "research":
            let again = lastTurn(body)
            let asked = again.isEmpty ? input : again
            return asked.dropFirst(9).prefix(3) + (asked.contains(" again: ") ? "-more" : "")
        default: return ""
        }
    }

    /// The last turn of a request that continues a conversation, else "".
    static func lastTurn(_ body: [String: Any]) -> String {
        let last = (body["input"] as? [[String: Any]])?.last?["content"] as? [[String: Any]]
        return last?.first?["text"] as? String ?? ""
    }

    static func kind(_ body: [String: Any]) -> String {
        let tools = (body["tools"] as? [[String: Any]] ?? []).compactMap { $0["type"] as? String }
        if tools.contains("google_maps") { return "building" }
        if (body["input"] as? String)?.hasPrefix("Research ") == true { return "research" }
        if lastTurn(body).hasPrefix("Research ") { return "research" }
        if body["tools"] != nil { return "dossier" }
        let input = body["input"] as? String ?? ""
        return input.contains("ALREADY WRITTEN") ? "replacements" : "statements"
    }

    private func handle(_ request: URLRequest) throws -> (Data, Int) {
        let path = request.url!.path.replacingOccurrences(of: "/v1beta", with: "")
        let body =
            request.httpBody.flatMap { try? JSONSerialization.jsonObject(with: $0) }
            as? [String: Any] ?? [:]
        log.append(Request(method: request.httpMethod!, path: path, body: body))
        guard request.value(forHTTPHeaderField: "x-goog-api-key") == Fixture.key else {
            return (Data(#"{"error":{"code":400,"message":"API key not valid."}}"#.utf8), 400)
        }
        switch request.httpMethod! {
        case "POST" where path == "/interactions" && body["store"] as? Bool == false:
            return (Data(#"{"id":"","status":"completed"}"#.utf8), 200)
        case "POST" where path == "/interactions":
            let tools = (body["tools"] as? [[String: Any]] ?? []).compactMap {
                $0["type"] as? String
            }
            if tools.contains("google_maps") && tools.contains("google_search") {
                return (
                    Data(
                        #"{"error":{"code":400,"message":"'google_maps' and 'google_search' cannot be combined in the same request."}}"#
                            .utf8), 400
                )
            }
            // Continuing a conversation Google no longer has fails.
            if let previous = body["previous_interaction_id"] as? String,
                kinds[previous] == nil || deleted.contains(previous)
            {
                return (Data(#"{"error":{"code":404,"message":"Not found."}}"#.utf8), 404)
            }
            created += 1
            let id = "job\(created)"
            kinds[id] = Self.kind(body)
            spots[id] = Self.spot(body)
            return (Data(#"{"id":"\#(id)","status":"in_progress"}"#.utf8), 200)
        case "POST":
            cancelled.insert(String(path.split(separator: "/")[1]))
            return (Data("{}".utf8), 200)
        case "DELETE":
            deleted.insert(String(path.split(separator: "/")[1]))
            return (Data("{}".utf8), 200)
        default:
            let id = String(path.split(separator: "/")[1])
            if cancelled.contains(id) { return (Self.reply(id, "cancelled", ""), 200) }
            let held =
                switch kinds[id] {
                case "building": holdBuildings
                case "research": holdResearch
                default: hold
                }
            if held { return (Self.reply(id, "in_progress", ""), 200) }
            switch kinds[id] {
            case "research":
                let person = spots[id] ?? ""
                if failSpots.contains(person) { return (Self.reply(id, "failed", ""), 200) }
                if noPageSpots.contains(person) {
                    return (Self.reply(id, "completed", "- Match: no page fits.", web: true), 200)
                }
                return (
                    Self.reply(id, "completed", "\(person) | studied at Escola Lumen", web: true),
                    200
                )
            case "building":
                let spot = spots[id] ?? ""
                if failSpots.contains(spot) { return (Self.reply(id, "failed", ""), 200) }
                return (Self.reply(id, "completed", Self.answer(spot), maps: true), 200)
            case "dossier":
                if failDossier { return (Self.reply(id, "failed", ""), 200) }
                return (
                    Self.reply(id, "completed", blockDossier ? "" : Fixture.dossier, web: true), 200
                )
            case "replacements":
                let text = emptyStatements ? Fixture.statements([]) : Fixture.replacementStatements
                return (Self.reply(id, "completed", text), 200)
            default:
                let text =
                    emptyStatements ? Fixture.statements([]) : Fixture.firstStatements(firstCount)
                return (Self.reply(id, "completed", text), 200)
            }
        }
    }

    static func answer(_ spot: String) -> String {
        "\(spot) | \(spot) Tower | Casa Azul | Rua das Flores | Baixa | Lisbon | high | the only block at the point"
    }

    static func reply(
        _ id: String, _ status: String, _ text: String, web: Bool = false, maps: Bool = false
    ) -> Data {
        var steps: [[String: Any]] = []
        if maps {
            steps.append([
                "type": "google_maps_call", "arguments": ["queries": ["apartments near me"]],
            ])
            steps.append(["type": "google_maps_result", "result": [["places": []]]])
        }
        if web {
            steps.append([
                "type": "google_search_call", "arguments": ["queries": ["studio lisbon"]],
            ])
            steps.append([
                "type": "google_search_result",
                "result": [["search_suggestions": Fixture.suggestion]],
            ])
        }
        if !text.isEmpty {
            steps.append([
                "type": "model_output",
                "content": [
                    [
                        "type": "text", "text": text,
                        "annotations": maps
                            ? [
                                [
                                    "type": "place_citation", "name": "Tower - Google Maps",
                                    "url": "https://maps.google.com/maps?cid=101",
                                    "place_id": "fictional-place",
                                ],
                                [
                                    "type": "place_citation", "name": "Not a web page",
                                    "url": "javascript:alert(1)",
                                ],
                            ]
                            : web
                                ? [
                                    [
                                        "type": "url_citation", "url": "https://example.org/lisbon",
                                        "title": "A city guide",
                                    ],
                                    [
                                        "type": "url_citation", "url": "ftp://example.org/file",
                                        "title": "Not a web page",
                                    ],
                                ] : [],
                    ]
                ],
            ])
        }
        let object: [String: Any] = [
            "id": id, "status": status, "steps": steps,
            "usage": [
                "total_input_tokens": 70000, "total_output_tokens": 20000,
                "total_thought_tokens": 30000, "total_cached_tokens": 0,
                "grounding_tool_count": [["type": "google_search", "count": web ? 40 : 0]],
            ],
        ]
        return try! JSONSerialization.data(withJSONObject: object)
    }
}

/// A fake Google with scripted answers, for one job at a time. Every request must carry the
/// key in its header and nowhere else.
final class FakeGoogle: GeminiTransport, @unchecked Sendable {
    enum Poll {
        case status(String, text: String = "")
        case lost
        case http(Int, String)
    }
    private let lock = NSLock()
    private var log: [(method: String, path: String)] = []
    var start: (Int, String)? = nil
    var startLost = false
    var polls: [Poll] = [.status("completed", text: "The report.")]
    var cancelEnds = true
    var deleteStatus = 200
    private var cancelled = Set<String>()
    private var created = 0

    func count(_ method: String, _ suffix: String = "") -> Int {
        lock.withLock { log.filter { $0.method == method && $0.path.hasSuffix(suffix) }.count }
    }
    /// Every delete asked for, in order, whether or not it worked.
    var deleted: [String] {
        lock.withLock {
            log.filter { $0.method == "DELETE" }.map {
                String($0.path.split(separator: "/").last!)
            }
        }
    }

    func send(_ request: URLRequest) async throws -> (Data, Int) {
        // As URLSession does: a cancelled task's request never leaves the Mac.
        if Task.isCancelled { throw URLError(.cancelled) }
        return try lock.withLock { try handle(request) }
    }

    private func handle(_ request: URLRequest) throws -> (Data, Int) {
        let key = Fixture.key
        let path = request.url!.path.replacingOccurrences(of: "/v1beta", with: "")
        precondition(request.value(forHTTPHeaderField: "x-goog-api-key") == key, "No key header")
        precondition(!request.url!.absoluteString.contains(key), "Key in the address")
        precondition(
            !(request.httpBody.map { String(decoding: $0, as: UTF8.self) } ?? "").contains(key),
            "Key in the body")
        log.append((request.httpMethod!, path))
        switch request.httpMethod! {
        case "POST" where path == "/interactions":
            created += 1
            if startLost { throw URLError(.networkConnectionLost) }
            if let start { return (Data(start.1.utf8), start.0) }
            let body = try JSONSerialization.jsonObject(with: request.httpBody!) as! [String: Any]
            precondition(body["background"] as? Bool == true && body["store"] as? Bool == true)
            return (Data(#"{"id":"job\#(created)","status":"in_progress"}"#.utf8), 200)
        case "POST":
            cancelled.insert(String(path.split(separator: "/")[1]))
            return (Data("{}".utf8), 200)
        case "DELETE":
            return (Data("{}".utf8), deleteStatus)
        default:
            let id = String(path.split(separator: "/")[1])
            if cancelEnds && cancelled.contains(id) { return (Self.reply(id, "cancelled"), 200) }
            let next = polls.count > 1 ? polls.removeFirst() : polls[0]
            switch next {
            case .status(let status, let text): return (Self.reply(id, status, text: text), 200)
            case .lost: throw URLError(.notConnectedToInternet)
            case .http(let status, let body): return (Data(body.utf8), status)
            }
        }
    }

    static func reply(_ id: String, _ status: String, text: String = "") -> Data {
        let object: [String: Any] = [
            "id": id, "status": status,
            "usage": [
                "total_input_tokens": 1_000_000, "total_cached_tokens": 500_000,
                "total_output_tokens": 10_000, "total_thought_tokens": 40_000,
                "grounding_tool_count": [["type": "google_search", "count": 50]],
            ],
            "steps": [
                ["type": "model_output", "content": [["type": "text", "text": "an early plan"]]],
                ["type": "google_search_call", "arguments": ["queries": ["a search"]]],
                [
                    "type": "model_output",
                    "content": [
                        [
                            "type": "text", "text": text,
                            "annotations": [
                                [
                                    "type": "url_citation", "url": "https://example.org/a",
                                    "title": "A",
                                ]
                            ],
                        ]
                    ],
                ],
                ["type": "thought", "summary": "thinking"],
            ],
        ]
        return try! JSONSerialization.data(withJSONObject: object)
    }
}

/// Virtual time: each sleep moves the clock on, after a real pause short enough for tests.
final class FakeClock: CloudClock, @unchecked Sendable {
    private let lock = NSLock()
    private var time = Date(timeIntervalSince1970: 2_000_000_000)
    func now() -> Date { lock.withLock { time } }
    func sleep(seconds: Double) async throws {
        try await Task.sleep(for: .milliseconds(1))
        lock.withLock { time += seconds }
    }
}

/// No waiting between polls.
struct InstantClock: CloudClock {
    func now() -> Date { Date() }
    func sleep(seconds: Double) async throws {
        try Task.checkCancellation()
        await Task.yield()
        try await Task.sleep(for: .milliseconds(2))
    }
}

/// A made-up run folder with its own job list, removed afterwards.
struct FlowWorld {
    let root: URL
    let run: URL
    let jobs: CloudJobList
    let engine = FakeCloudEngine()
    let google = FakeCloudGoogle()
    let keys = MemoryKeyStore()

    init() {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(
            "atlas-cloud-flow-\(UUID().uuidString)")
        run = root.appendingPathComponent("Runs/fictional-run")
        try! FileManager.default.createDirectory(at: run, withIntermediateDirectories: true)
        jobs = CloudJobList(file: root.appendingPathComponent("CloudJobs.json"))
    }

    /// Another made-up run beside the first.
    func otherRun() throws -> URL {
        let other = root.appendingPathComponent("Runs/another-run")
        try FileManager.default.createDirectory(at: other, withIntermediateDirectories: true)
        return other
    }

    @MainActor func model() -> CloudModel {
        let model = CloudModel(
            engine: engine, keys: keys,
            gemini: GeminiClient(
                base: URL(string: "http://127.0.0.1:9/v1beta")!, transport: google),
            jobs: jobs)
        model.clock = InstantClock()
        model.pollSeconds = 0
        model.today = { ISO8601DateFormatter().date(from: "2026-12-17T12:00:00Z")! }
        return model
    }

    func remove() { try? FileManager.default.removeItem(at: root) }
}

/// The key, kept in memory instead of the Keychain. Counts how often it is read.
final class MemoryKeyStore: KeyStore, @unchecked Sendable {
    private let lock = NSLock()
    private var key: String?
    private var count = 0
    var loads: Int { lock.withLock { count } }

    func load() throws -> String? {
        lock.withLock {
            count += 1
            return key
        }
    }
    func save(_ key: String) throws {
        let key = try KeyStoreProblem.check(key)
        lock.withLock { self.key = key }
    }
    func delete() throws { lock.withLock { key = nil } }
}

func permissions(_ url: URL) -> Int {
    (try! FileManager.default.attributesOfItem(atPath: url.path)[.posixPermissions] as! NSNumber)
        .intValue
}

/// Waits for the model to finish what it is doing, after a moment for work it has queued
/// to begin.
@MainActor func settle(_ model: CloudModel, seconds: Double = 10) async {
    try? await Task.sleep(for: .milliseconds(20))
    await until("idle: \(String(describing: model.activity))", seconds: seconds) {
        !model.running && model.activity == nil
    }
}

/// Waits until `done` holds, instead of pausing for a fixed time.
@MainActor func until(_ what: String, seconds: Double = 10, _ done: () -> Bool) async {
    let end = Date().addingTimeInterval(seconds)
    while !done() {
        precondition(Date() < end, "Timed out waiting for \(what)")
        try? await Task.sleep(for: .milliseconds(5))
    }
}
