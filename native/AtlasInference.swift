import CoreImage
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
    let id: String
    let prompt: String
    let image: String?
    let schema: String
    let maxTokens: Int
    let traceTokens: Bool?
    enum CodingKeys: String, CodingKey {
        case id, prompt, image, schema
        case maxTokens = "max_tokens"
        case traceTokens = "trace_tokens"
    }
    var fullPrompt: String {
        func describe(_ value: [String: Any]) -> Any {
            if let values = value["enum"] { return ["allowed_values": values] }
            if let properties = value["properties"] as? [String: [String: Any]] {
                return properties.mapValues(describe)
            }
            if let choices = value["anyOf"] as? [[String: Any]] {
                return ["one_of": choices.map(describe)]
            }
            if let items = value["items"] as? [String: Any] {
                return ["array_of": describe(items), "maximum_items": value["maxItems"] ?? 100]
            }
            return value["type"] ?? "value"
        }
        guard
            let value = try? JSONSerialization.jsonObject(with: Data(schema.utf8))
                as? [String: Any],
            let data = try? JSONSerialization.data(
                withJSONObject: describe(value), options: [.sortedKeys]),
            let concise = String(data: data, encoding: .utf8)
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
                                    let input = try await prepareAtlasInput(
                                        request, context: context)
                                    counts.append([
                                        "id": request.id, "input_tokens": input.text.tokens.size,
                                    ])
                                } catch {
                                    counts.append([
                                        "id": request.id, "error": error.localizedDescription,
                                    ])
                                }
                            }
                            try emit(["measurements": counts])
                            Memory.clearCache()
                            continue
                        }
                        if let envelope = try? JSONDecoder().decode(
                            BatchEnvelope.self, from: Data(line.utf8))
                        {
                            try await emit(
                                observeBatch(
                                    envelope.batch, context: context, tokenizer: grammarTokenizer))
                            Memory.clearCache()
                            continue
                        }
                        let request = try JSONDecoder().decode(Request.self, from: Data(line.utf8))
                        requestID = request.id
                        let batch = try await observeBatch(
                            [request], context: context, tokenizer: grammarTokenizer)
                        var response = (batch["results"] as! [[String: Any]])[0]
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
