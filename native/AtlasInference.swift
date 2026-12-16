import CoreImage
import CryptoKit
import Darwin
import Foundation
import MLX
import MLXGuidedGeneration
import MLXHuggingFace
import MLXLMCommon
import MLXVLM
import Metal
import Tokenizers

struct Request: Decodable {
    struct Reasoning: Decodable {
        let profile: String
        let maxTokens: Int
        let templateSHA256: String
        enum CodingKeys: String, CodingKey {
            case profile
            case maxTokens = "max_tokens"
            case templateSHA256 = "template_sha256"
        }
    }
    static let reasoningProfile = "gemma4-thought-json-v1"
    // A separate capability preserves the original profile's frozen ceiling.
    static let extendedReasoningProfile = "gemma4-thought-json-v2"
    // Evaluation profile: model-author sampling in the thought channel only.
    // A fixed per-request seed makes trials reproducible and order independent.
    static let sampledReasoningProfile = "gemma4-thought-json-v3"
    // Production profile: V2's greedy sampler and limits, but a thought that
    // reaches its budget is closed by the worker ("budget forcing") and the
    // constrained answer follows, instead of failing the request.
    static let forcedCloseReasoningProfile = "gemma4-thought-json-v4"
    static func reasoningLimit(_ profile: String) -> Int {
        switch profile {
        case reasoningProfile: return 768
        case extendedReasoningProfile: return 3840
        case sampledReasoningProfile: return 3840
        case forcedCloseReasoningProfile: return 3840
        default: return 0
        }
    }
    static let reasoningTemplate =
        "36e3a42e5cf14cd0020e72d92e1fdd9970f59b82170e421f0cbe1bb42bead3f0"
    let id: String
    let prompt: String
    let image: String?
    let schema: String
    let maxTokens: Int
    let traceTokens: Bool?
    let reasoning: Reasoning?
    /// Optional region of the oriented image to show the model instead of the
    /// whole photo: normalized [x, y, width, height] from the top-left corner.
    let crop: [Double]?
    /// Optional outlined, labelled regions drawn on the image before any crop.
    let marks: [ImageMark]?
    /// Optional instructions shared by many requests. They are placed before
    /// the image and the request-specific prompt so their prefill is cached.
    let prefix: String?
    /// Evaluation switches; both default to on.
    let prefixCache: Bool?
    let fastForward: Bool?
    enum CodingKeys: String, CodingKey {
        case id, prompt, image, schema, reasoning, crop, marks, prefix
        case maxTokens = "max_tokens"
        case traceTokens = "trace_tokens"
        case prefixCache = "prefix_cache"
        case fastForward = "fast_forward"
    }
    var fullPrompt: String {
        // Fields are listed in `required` order: the grammar makes the model
        // write them in that order, so the description must agree with it.
        func text(_ value: Any) throws -> String {
            let data = try JSONSerialization.data(
                withJSONObject: value, options: [.sortedKeys, .fragmentsAllowed])
            return String(decoding: data, as: UTF8.self)
        }
        func object(_ pairs: [(String, String)]) throws -> String {
            "{" + (try pairs.map { try text($0.0) + ":" + $0.1 }).joined(separator: ",") + "}"
        }
        func describe(_ value: [String: Any]) throws -> String {
            if let values = value["enum"] { return try object([("allowed_values", text(values))]) }
            if let properties = value["properties"] as? [String: [String: Any]] {
                let order = value["required"] as? [String] ?? []
                let names = properties.keys.sorted { left, right in
                    let a = order.firstIndex(of: left) ?? Int.max
                    let b = order.firstIndex(of: right) ?? Int.max
                    return a == b ? left < right : a < b
                }
                return try object(names.map { ($0, try describe(properties[$0]!)) })
            }
            if let choices = value["anyOf"] as? [[String: Any]] {
                return try object([
                    ("one_of", "[" + (try choices.map(describe)).joined(separator: ",") + "]")
                ])
            }
            if let items = value["items"] as? [String: Any] {
                return try object([
                    ("array_of", describe(items)),
                    ("maximum_items", text(value["maxItems"] ?? 100)),
                ])
            }
            return try text(value["type"] ?? "value")
        }
        guard
            let value = try? JSONSerialization.jsonObject(with: Data(schema.utf8))
                as? [String: Any],
            let concise = try? describe(value)
        else { return prompt + "\nOutput schema:\n" + schema }
        return prompt + "\n\nOutput fields and allowed values (all required):\n" + concise
    }
}
struct BatchEnvelope: Decodable { let batch: [Request] }
struct MeasureEnvelope: Decodable { let measure: [Request] }

func emit(_ object: [String: Any]) throws {
    var bytes = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
    bytes.append(10)
    try FileHandle.standardOutput.write(contentsOf: bytes)
}

@main struct AtlasInference {
    static func main() async {
        let parent = getppid()
        let watchdog = DispatchSource.makeTimerSource(queue: .global(qos: .utility))
        watchdog.schedule(deadline: .now() + 1, repeating: 1)
        watchdog.setEventHandler { @Sendable [parent] in if getppid() != parent { _exit(0) } }
        watchdog.resume()
        do {
            if CommandLine.arguments.count == 2, CommandLine.arguments[1] == "--self-test-cache" {
                try emit(Device.withDefaultDevice(.cpu) { try cacheSelfTest() })
                return
            }
            guard CommandLine.arguments.count == 3, CommandLine.arguments[1] == "--model" else {
                throw NSError(
                    domain: "AtlasInference", code: 1,
                    userInfo: [NSLocalizedDescriptionKey: "Expected --model LOCAL_DIRECTORY"])
            }
            let physicalMemory = ProcessInfo.processInfo.physicalMemory
            guard physicalMemory >= 16 * 1024 * 1024 * 1024 else {
                throw NSError(
                    domain: "AtlasInference", code: 3,
                    userInfo: [
                        NSLocalizedDescriptionKey:
                            "Library Atlas requires at least 16 GB of unified memory for its local model."
                    ])
            }
            guard let metal = MTLCreateSystemDefaultDevice(), metal.hasUnifiedMemory else {
                throw NSError(
                    domain: "AtlasInference", code: 4,
                    userInfo: [
                        NSLocalizedDescriptionKey:
                            "Library Atlas requires an Apple Silicon Mac with an available Metal GPU."
                    ])
            }
            let metalDeviceName = metal.name
            let directory = URL(fileURLWithPath: CommandLine.arguments[2])
            Memory.cacheLimit = 128 * 1024 * 1024
            let started = ProcessInfo.processInfo.systemUptime
            let context = try await VLMModelFactory.shared.load(
                from: directory, using: #huggingFaceTokenizerLoader())
            let templateDigest =
                (try? Data(contentsOf: directory.appendingPathComponent("chat_template.jinja")))
                .map { SHA256.hash(data: $0).map { String(format: "%02x", $0) }.joined() } ?? ""
            let reasoningAvailable =
                context.model is Gemma4Unified
                && templateDigest == Request.reasoningTemplate
            func validateReasoning(_ request: Request) throws {
                if let reasoning = request.reasoning {
                    guard reasoningAvailable, reasoning.templateSHA256 == templateDigest else {
                        throw NSError(
                            domain: "AtlasReasoning", code: 1,
                            userInfo: [
                                NSLocalizedDescriptionKey: "Pinned reasoning template unavailable"
                            ])
                    }
                }
            }
            jsonWhitespaceTokens =
                WhitespaceTokenBias.compute(tokenizer: context.tokenizer).tokenIDs
            let vocabulary = TokenizerVocabExtractor.extractForGrammar(from: context.tokenizer)
            let grammarTokenizer = try GrammarTokenizer(
                vocab: vocabulary.vocab, vocabType: vocabulary.vocabType,
                eosTokenId: Int32(context.tokenizer.eosTokenId ?? 0))
            // Keep the active model's GPU buffers resident within Metal's own
            // recommended working set. The ticket restores the previous limit
            // on normal exit, errors, and cancellation; process exit frees it too.
            let wiredBudget = GPU.maxRecommendedWorkingSetBytes() ?? 0
            let ticket = WiredMemoryTicket(size: wiredBudget, policy: MLX.WiredMaxPolicy())
            try await ticket.withWiredLimit {
                try emit([
                    "ready": "atlas-guided-v3",
                    "startup_seconds": ProcessInfo.processInfo.systemUptime - started,
                    "protocol": 3, "decoder": "independent-greedy-no-splice", "model_copies": 1,
                    "max_batch_width": 4, "max_input_tokens": 8192,
                    "text_prefill_chunk_tokens": 128, "wired_limit_requested_bytes": wiredBudget,
                    "physical_memory_bytes": physicalMemory, "metal_device": metalDeviceName,
                    "reasoning_profiles": reasoningAvailable
                        ? [
                            Request.reasoningProfile, Request.extendedReasoningProfile,
                            Request.sampledReasoningProfile, Request.forcedCloseReasoningProfile,
                        ] : [],
                    "reasoning_template_sha256": templateDigest,
                    "image_crop": true,
                    "image_marks": true,
                    "prompt_prefix": true,
                    "prefix_cache_entries": PrefixStore.maximumEntries,
                    "grammar_fast_forward": true,
                ])
                while let line = readLine() {
                    var requestID = "unknown"
                    do {
                        guard line.utf8.count <= 512 * 1024 else {
                            throw NSError(domain: "AtlasInference", code: 2)
                        }
                        if let envelope = try? JSONDecoder().decode(
                            MeasureEnvelope.self, from: Data(line.utf8))
                        {
                            guard (1...16).contains(envelope.measure.count) else {
                                throw NSError(domain: "AtlasInference", code: 6)
                            }
                            var counts: [[String: Any]] = []
                            for request in envelope.measure {
                                do {
                                    try validateReasoning(request)
                                    let input = try await prepareAtlasInput(
                                        request, context: context)
                                    counts.append([
                                        "id": request.id, "input_tokens": input.text.tokens.size,
                                    ])
                                } catch {
                                    var row: [String: Any] = [
                                        "id": request.id, "error": error.localizedDescription,
                                    ]
                                    // The engine trims evidence only on this stable code.
                                    if let code = AtlasErrorCode.of(error) {
                                        row["error_code"] = code
                                    }
                                    counts.append(row)
                                }
                            }
                            try emit(["measurements": counts])
                            Memory.clearCache()
                            continue
                        }
                        if let envelope = try? JSONDecoder().decode(
                            BatchEnvelope.self, from: Data(line.utf8))
                        {
                            guard envelope.batch.allSatisfy({ $0.reasoning == nil }) else {
                                throw NSError(
                                    domain: "AtlasReasoning", code: 2,
                                    userInfo: [
                                        NSLocalizedDescriptionKey:
                                            "Reasoning requires an independent single request"
                                    ])
                            }
                            try await emit(
                                observeBatch(
                                    envelope.batch, context: context, tokenizer: grammarTokenizer))
                            Memory.clearCache()
                            continue
                        }
                        let request = try JSONDecoder().decode(Request.self, from: Data(line.utf8))
                        requestID = request.id
                        try validateReasoning(request)
                        if request.reasoning != nil {
                            try await emit(
                                observeReasoned(
                                    request, context: context, tokenizer: grammarTokenizer))
                            Memory.clearCache()
                            continue
                        }
                        let batch = try await observeBatch(
                            [request], context: context, tokenizer: grammarTokenizer)
                        guard let results = batch["results"] as? [[String: Any]],
                            var response = results.first
                        else { throw NSError(domain: "AtlasInference", code: 7) }
                        for key in ["seconds", "prefill_seconds", "peak_mlx_bytes"] {
                            response[key] = batch[key]
                        }
                        try emit(response)
                    } catch { try emit(["id": requestID, "error": error.localizedDescription]) }
                    Memory.clearCache()
                }
            }
        } catch {
            try? emit(["error": error.localizedDescription])
            exit(1)
        }
    }
}
