import CoreImage
import CoreText
import Foundation
import MLX
import MLXGuidedGeneration
import MLXLMCommon
import MLXVLM

/// Token IDs that decode to JSON whitespace only, set once at startup. The
/// grammar allows unlimited whitespace between JSON tokens, and a model can
/// fall into emitting it until the output budget runs out.
nonisolated(unsafe) var jsonWhitespaceTokens = Set<Int>()
/// Consecutive whitespace tokens after which whitespace stays blocked for the
/// rest of that answer, as in MLXGuidedGeneration's WhitespaceRunTracker.
let whitespaceRunLimit = 3

/// Tracks one answer's whitespace run; latches once the limit is reached.
struct WhitespaceGuard {
    private var run = 0
    private(set) var latched = false
    mutating func record(_ token: Int) {
        run = jsonWhitespaceTokens.contains(token) ? run + 1 : 0
        if run >= whitespaceRunLimit { latched = true }
    }
}

private struct DecodeRow {
    let request: Request
    let inputIndex: Int
    let grammar: GrammarConstraint
    var cache: [KVCache]
    var position: Int
    var tokens: [Int] = []
    /// Tokens the grammar has accepted but the model has not yet read. One
    /// sampled token, followed by any grammar-forced tokens. Empty when done.
    var queue: [Int] = []
    var error: String?
    var whitespace = WhitespaceGuard()
    var forcedTokens = 0
    var active: Bool { !queue.isEmpty }
}

/// One outlined, labelled region drawn on the image before the model sees it,
/// so the model can tell which supplied face is which.
struct ImageMark: Decodable {
    let label: String
    /// Normalized [x, y, width, height] of the oriented image, top-left origin.
    let box: [Double]
}

private let markContext = CIContext(options: [.useSoftwareRenderer: false])

/// Draws each mark as a yellow outline with its label on a yellow tag just
/// above the box (inside it when the box touches the top of the view). `view`
/// is the crop the model will see, normalized like the marks: line and label
/// sizes and tag placement follow it, not the whole photo.
func drawMarks(_ image: CIImage, _ marks: [ImageMark], view: [Double]? = nil) throws -> CIImage {
    func invalid(_ message: String) -> NSError {
        NSError(domain: "AtlasBatch", code: 2, userInfo: [NSLocalizedDescriptionKey: message])
    }
    guard marks.count <= 8 else { throw invalid("Too many image marks") }
    let extent = image.extent.integral
    let width = Int(extent.width)
    let height = Int(extent.height)
    guard width >= 16, height >= 16,
        let source = markContext.createCGImage(image, from: extent),
        let space = CGColorSpace(name: CGColorSpace.sRGB),
        let canvas = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
            space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { throw invalid("Cannot draw image marks") }
    let full = CGRect(x: 0, y: 0, width: width, height: height)
    canvas.draw(source, in: full)
    let visible =
        (view?.count == 4 ? view : nil).map {
            CGRect(
                x: $0[0] * Double(width), y: (1 - $0[1] - $0[3]) * Double(height),
                width: $0[2] * Double(width), height: $0[3] * Double(height)
            ).intersection(full)
        } ?? full
    let side = min(visible.width, visible.height)
    let stroke = max(2, side * 0.005)
    let font = CTFontCreateWithName("Helvetica-Bold" as CFString, max(14, side * 0.035), nil)
    let yellow = CGColor(srgbRed: 1, green: 0.85, blue: 0, alpha: 1)
    let ink = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    for mark in marks {
        guard mark.box.count == 4, mark.box.allSatisfy({ $0.isFinite && $0 >= 0 && $0 <= 1 }),
            mark.box[2] > 0, mark.box[3] > 0, (1...4).contains(mark.label.count)
        else { throw invalid("Invalid image mark") }
        // Core Graphics' origin is bottom-left; the request's is top-left.
        let box = CGRect(
            x: mark.box[0] * Double(width), y: (1 - mark.box[1] - mark.box[3]) * Double(height),
            width: mark.box[2] * Double(width), height: mark.box[3] * Double(height)
        ).intersection(full)
        canvas.setStrokeColor(yellow)
        canvas.setLineWidth(stroke)
        canvas.stroke(box.insetBy(dx: stroke / 2, dy: stroke / 2))
        let text = NSAttributedString(
            string: mark.label,
            attributes: [
                NSAttributedString.Key(kCTFontAttributeName as String): font,
                NSAttributedString.Key(kCTForegroundColorAttributeName as String): ink,
            ])
        let line = CTLineCreateWithAttributedString(text)
        var ascent: CGFloat = 0
        var descent: CGFloat = 0
        let textWidth = CGFloat(CTLineGetTypographicBounds(line, &ascent, &descent, nil))
        let pad = stroke * 1.5
        var tag = CGRect(
            x: box.minX, y: box.maxY, width: textWidth + 2 * pad,
            height: ascent + descent + 2 * pad)
        if tag.maxY > visible.maxY { tag.origin.y = box.maxY - tag.height }
        tag.origin.x = min(max(visible.minX, tag.origin.x), visible.maxX - tag.width)
        canvas.setFillColor(yellow)
        canvas.fill(tag)
        canvas.textPosition = CGPoint(x: tag.minX + pad, y: tag.minY + pad + descent)
        CTLineDraw(line, canvas)
    }
    guard let drawn = canvas.makeImage() else { throw invalid("Cannot draw image marks") }
    return CIImage(cgImage: drawn)
}

func prepareAtlasInput(_ request: Request, context: ModelContext) async throws -> LMInput {
    guard (64...2048).contains(request.maxTokens) else {
        throw NSError(
            domain: "AtlasBatch", code: 2,
            userInfo: [NSLocalizedDescriptionKey: "Output limit must be 64...2048"])
    }
    if let reasoning = request.reasoning {
        guard request.image == nil, request.traceTokens != true,
            Request.reasoningLimit(reasoning.profile) > 0,
            reasoning.templateSHA256 == Request.reasoningTemplate,
            reasoning.maxTokens > 0,
            reasoning.maxTokens <= Request.reasoningLimit(reasoning.profile),
            context.model is Gemma4Unified
        else {
            throw NSError(
                domain: "AtlasReasoning", code: 2,
                userInfo: [
                    NSLocalizedDescriptionKey: "Unsupported reasoning profile, modality or budget"
                ])
        }
    }
    var images: [UserInput.Image] = []
    if let path = request.image {
        guard
            var image = CIImage(
                contentsOf: URL(fileURLWithPath: path), options: [.applyOrientationProperty: true])
        else {
            throw NSError(
                domain: "AtlasBatch", code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Cannot decode selected image"])
        }
        if let marks = request.marks, !marks.isEmpty {
            // Marks use whole-image coordinates, so draw them before any crop.
            image = try drawMarks(image, marks, view: request.crop)
        }
        if let crop = request.crop {
            guard crop.count == 4, crop.allSatisfy({ $0.isFinite && $0 >= 0 && $0 <= 1 }),
                crop[2] > 0, crop[3] > 0, crop[0] + crop[2] <= 1.0001, crop[1] + crop[3] <= 1.0001
            else {
                throw NSError(
                    domain: "AtlasBatch", code: 2,
                    userInfo: [NSLocalizedDescriptionKey: "Invalid image crop"])
            }
            // Core Image's origin is bottom-left; the request's is top-left.
            let full = image.extent
            let region = CGRect(
                x: full.minX + crop[0] * full.width,
                y: full.minY + (1 - crop[1] - crop[3]) * full.height,
                width: crop[2] * full.width, height: crop[3] * full.height
            ).integral.intersection(full)
            guard region.width >= 16, region.height >= 16 else {
                throw NSError(
                    domain: "AtlasBatch", code: 2,
                    userInfo: [NSLocalizedDescriptionKey: "Image crop is too small"])
            }
            images.append(
                .ciImage(
                    image.cropped(to: region).transformed(
                        by: CGAffineTransform(translationX: -region.minX, y: -region.minY))))
        } else {
            images.append(.ciImage(image))
        }
    }
    let thinking: [String: any Sendable] = ["enable_thinking": request.reasoning != nil]
    var input: UserInput
    if let prefix = request.prefix, !prefix.isEmpty {
        // Shared instructions first, then the image, then request-specific text.
        // The template trims and joins parts, so text-only prompts keep one part.
        var content: [[String: String]] = []
        if images.isEmpty {
            content.append(["type": "text", "text": prefix + "\n" + request.fullPrompt])
        } else {
            content.append(["type": "text", "text": prefix])
            content.append(contentsOf: images.map { _ in ["type": "image"] })
            content.append(["type": "text", "text": request.fullPrompt])
        }
        input = UserInput(
            messages: [["role": "user", "content": content]], images: images,
            additionalContext: thinking)
        input.processing = .init(resize: nil)
    } else {
        input = UserInput(
            chat: [.user(request.fullPrompt, images: images)], processing: .init(resize: nil),
            additionalContext: thinking)
    }
    var prepared = try await context.processor.prepare(input: input)
    if let reasoning = request.reasoning {
        // The pinned Gemma template leaves an unprimed model turn when thinking
        // is enabled. Prime its documented thought channel, never a JSON prefix.
        let prefix = context.tokenizer.encode(text: "<|channel>thought\n", addSpecialTokens: false)
        let prefixShape = prepared.text.tokens.ndim == 2 ? [1, prefix.count] : [prefix.count]
        let tokens = concatenated(
            [prepared.text.tokens, MLXArray(prefix).reshaped(prefixShape)], axis: -1)
        let mask = prepared.text.mask.map {
            concatenated([$0, MLXArray.ones(prefixShape, dtype: $0.dtype)], axis: -1)
        }
        prepared = LMInput(tokens: tokens, mask: mask)
        guard prepared.text.tokens.size <= 6144,
            prepared.text.tokens.size + reasoning.maxTokens + request.maxTokens <= 8192
        else {
            throw NSError(
                domain: "AtlasReasoning", code: 3,
                userInfo: [NSLocalizedDescriptionKey: "Reasoning input/context budget exceeded"])
        }
    }
    guard prepared.text.tokens.size <= 8192 else {
        throw NSError(
            domain: "AtlasBatch", code: 3,
            userInfo: [NSLocalizedDescriptionKey: "Input exceeds 8192 tokens"])
    }
    return prepared
}

/// Stable machine-readable codes in worker replies. Messages are for people;
/// the engine branches only on these codes.
enum AtlasErrorCode {
    static let inputTooLong = "input_too_long"

    static func of(_ error: Error) -> String? {
        let error = error as NSError
        guard error.code == 3, ["AtlasBatch", "AtlasReasoning"].contains(error.domain) else {
            return nil
        }
        return inputTooLong
    }
}

/// Keeps the KV caches of a few shared prompt prefixes in this process. Entries
/// are keyed by exact token IDs, so any change of instructions or template is a
/// miss, never a wrong reuse. Only text before the first image is cached.
final class PrefixStore {
    static let maximumEntries = 2
    static let minimumTokens = 256
    static let maximumBytes = 1_536 * 1024 * 1024
    struct Entry {
        let tokens: [Int32]
        let cache: [KVCache]
        let bytes: Int
        var used: Int
    }
    var entries: [Entry] = []
    /// Token lists of recent text-only prompts, to discover shared prefixes
    /// of requests that do not mark one explicitly.
    var recent: [[Int32]] = []
    var clock = 0

    func lookup(_ tokens: ArraySlice<Int32>) -> Int? {
        let index = entries.indices.filter { tokens.starts(with: entries[$0].tokens) }
            .max { entries[$0].tokens.count < entries[$1].tokens.count }
        if let index {
            clock += 1
            entries[index].used = clock
        }
        return index
    }

    func insert(_ tokens: [Int32], cache: [KVCache]) {
        let bytes = cache.flatMap { $0.state }.reduce(0) { $0 + $1.nbytes }
        clock += 1
        entries.append(Entry(tokens: tokens, cache: cache, bytes: bytes, used: clock))
        while entries.count > Self.maximumEntries
            || (entries.count > 1 && entries.reduce(0, { $0 + $1.bytes }) > Self.maximumBytes)
        {
            let oldest = entries.indices.min { entries[$0].used < entries[$1].used }!
            entries.remove(at: oldest)
        }
    }

    func remember(_ tokens: [Int32]) {
        recent.removeAll { $0 == tokens }
        recent.append(tokens)
        if recent.count > 4 { recent.removeFirst() }
    }
}
nonisolated(unsafe) let prefixStore = PrefixStore()

private func commonPrefix(_ a: ArraySlice<Int32>, _ b: [Int32]) -> Int {
    var count = 0
    for (x, y) in zip(a, b) {
        if x != y { break }
        count += 1
    }
    return count
}

struct Prefilled {
    let logits: MLXArray
    let cache: [KVCache]
    /// "hit", "stored" or "none", with the reused or stored prefix length.
    let prefixState: String
    let prefixTokens: Int
}

/// Prefills one request. A shared text prefix is computed once and copied for
/// later requests; only the remaining tokens (including any image) are run.
func prefillPrompt(
    _ prepared: LMInput, request: Request, context: ModelContext, parameters: GenerateParameters
) throws -> Prefilled {
    func run(_ input: LMInput, _ cache: [KVCache]) throws -> MLXArray {
        switch try context.model.prepare(
            input, cache: cache, state: nil, prefill: parameters.prefill)
        {
        case .logits(let output): return output.logits
        case .tokens(let remaining):
            return context.model(remaining.tokens.reshaped([1, -1]), cache: cache)
        }
    }
    func full() throws -> Prefilled {
        let cache = try context.model.newCache(parameters: parameters)
        let logits = try run(prepared, cache)
        return Prefilled(logits: logits, cache: cache, prefixState: "none", prefixTokens: 0)
    }
    let tokens = prepared.text.tokens.reshaped([-1]).asType(.int32).asArray(Int32.self)
    let hasMedia = prepared.image != nil || prepared.video != nil || prepared.audio != nil
    // Text after the first image belongs to that request; the image block
    // itself starts with its begin-of-image token.
    var limit = tokens.count - 1
    if hasMedia {
        guard let unified = context.model as? Gemma4Unified,
            let start = tokens.firstIndex(where: {
                Int($0) == unified.config.boiTokenId || Int($0) == unified.config.imageTokenId
            })
        else { return try full() }
        limit = start
    }
    guard request.prefixCache != false, context.model is Gemma4Unified,
        limit >= PrefixStore.minimumTokens
    else { return try full() }
    let head = tokens[..<limit]
    var length = 0
    var state = "hit"
    if let index = prefixStore.lookup(head) {
        length = prefixStore.entries[index].tokens.count
    } else {
        // Images mark their boundary; text-only prompts share what recent
        // prompts or stored prefixes have in common with this one.
        length =
            hasMedia && request.prefix != nil
            ? limit
            : (prefixStore.recent + prefixStore.entries.map(\.tokens)).map {
                commonPrefix(head, $0)
            }.max() ?? 0
        state = "stored"
    }
    if !hasMedia { prefixStore.remember(tokens) }
    guard length >= PrefixStore.minimumTokens else { return try full() }
    if state == "stored" {
        let cache = try context.model.newCache(parameters: parameters)
        let prefixTokens = MLXArray(Array(tokens[..<length])).reshaped([1, -1])
        _ = try run(LMInput(text: .init(tokens: prefixTokens)), cache)
        eval(cache.flatMap { $0.state })
        // Sliding layers need only their window for any continuation.
        try normalizeWindows(cache)
        eval(cache.flatMap { $0.state })
        prefixStore.insert(Array(tokens[..<length]), cache: cache)
    }
    guard
        let entry = prefixStore.entries.first(where: {
            $0.tokens.count == length && head.starts(with: $0.tokens)
        })
    else { return try full() }
    let cache = entry.cache.map { $0.copy() }
    let rest = MLXArray(Array(tokens[length...])).reshaped([1, -1])
    let suffix = LMInput(
        text: .init(tokens: rest), image: prepared.image, video: prepared.video,
        audio: prepared.audio)
    let logits = try run(suffix, cache)
    return Prefilled(logits: logits, cache: cache, prefixState: state, prefixTokens: length)
}

// One synchronous cache from prefill through natural thought-channel closure
// and JSON decoding. No reasoning text enters the response or diagnostic log.
func reasoningDiagnostics(_ tokens: [Int]) -> [String: Any] {
    // Aggregate repetition only: never serialize token IDs or decoded thoughts.
    let width = 16
    var grams: [[Int]: Int] = [:]
    if tokens.count >= width {
        for start in 0...(tokens.count - width) {
            grams[Array(tokens[start..<(start + width)]), default: 0] += 1
        }
    }
    let total = max(0, tokens.count - width + 1)
    return [
        "version": 1, "tokens": tokens.count, "unique_tokens": Set(tokens).count,
        "repeated_16gram_fraction": total == 0 ? 0.0 : Double(total - grams.count) / Double(total),
        "maximum_16gram_occurrences": grams.values.max() ?? 0,
    ]
}

func observeReasoned(_ request: Request, context: ModelContext, tokenizer: GrammarTokenizer)
    async throws -> [String: Any]
{
    let started = ProcessInfo.processInfo.systemUptime
    let reasoning = request.reasoning!
    var reasonCount = 0
    var reasonTokens: [Int] = []
    var answer: [Int] = []
    var closed = false
    var inputCount = 0
    var reasoningSeconds = 0.0
    var prefillSeconds = 0.0
    var response: [String: Any] = [
        "id": request.id, "reasoning_profile": reasoning.profile,
        "reasoning_template_sha256": reasoning.templateSHA256,
    ]
    do {
        let prepared = try await prepareAtlasInput(request, context: context)
        inputCount = prepared.text.tokens.size
        let inputTokens = prepared.text.tokens.asArray(Int32.self).map(Int.init)
        let systemPrefix = context.tokenizer.encode(
            text: "<bos><|turn>system\n<|think|>\n<turn|>\n", addSpecialTokens: false)
        let thoughtSuffix = context.tokenizer.encode(
            text: "<|turn>model\n<|channel>thought\n", addSpecialTokens: false)
        response["reasoning_input_diagnostics"] = [
            "system_thinking_prefix_matches": inputTokens.starts(with: systemPrefix),
            "thought_suffix_matches": inputTokens.suffix(thoughtSuffix.count).elementsEqual(
                thoughtSuffix),
            "thinking_marker_count": inputTokens.filter {
                $0 == context.tokenizer.convertTokenToId("<|think|>")
            }.count,
            "close_marker_count": inputTokens.filter {
                $0 == context.tokenizer.convertTokenToId("<channel|>")
            }.count,
        ]
        let sampled = reasoning.profile == Request.sampledReasoningProfile
        var parameters = GenerateParameters(
            maxTokens: request.maxTokens + reasoning.maxTokens,
            temperature: sampled ? 1 : 0, topP: sampled ? 0.95 : 1,
            topK: sampled ? 64 : 0, seed: 0)
        let sampler = parameters.sampler()
        response["reasoning_sampler"] =
            sampled ? "temperature-1-top-p-0.95-top-k-64-seed-0" : "greedy"
        parameters.prefill.stepSize = 128
        let prefilled = try prefillPrompt(
            prepared, request: request, context: context, parameters: parameters)
        let cache = prefilled.cache
        var logits = prefilled.logits
        response["prefix_cache"] = prefilled.prefixState
        response["prefix_tokens"] = prefilled.prefixTokens
        eval([logits] + cache.flatMap { $0.state })
        prefillSeconds = ProcessInfo.processInfo.systemUptime - started
        guard let close = context.tokenizer.convertTokenToId("<channel|>"),
            let open = context.tokenizer.convertTokenToId("<|channel>"), close != open,
            context.tokenizer.encode(text: "<channel|>", addSpecialTokens: false) == [close]
        else {
            throw NSError(
                domain: "AtlasReasoning", code: 4,
                userInfo: [NSLocalizedDescriptionKey: "Reasoning tokenizer protocol mismatch"])
        }
        var stops = context.configuration.eosTokenIds
        if let eos = context.tokenizer.eosTokenId { stops.insert(eos) }
        stops.formUnion(
            context.configuration.extraEOSTokens.compactMap {
                context.tokenizer.convertTokenToId($0)
            })
        let reasonStarted = ProcessInfo.processInfo.systemUptime
        do {
            defer { reasoningSeconds = ProcessInfo.processInfo.systemUptime - reasonStarted }
            while reasonCount < reasoning.maxTokens {
                let token = try autoreleasepool {
                    let selected = sampler.sample(logits: logits[0..., -1, 0...])
                    eval(selected)
                    let token = selected.item(Int.self)
                    reasonCount += 1
                    reasonTokens.append(token)
                    guard !stops.contains(token), token != open else {
                        throw NSError(
                            domain: "AtlasReasoning", code: 5,
                            userInfo: [
                                NSLocalizedDescriptionKey:
                                    "Reasoning ended before a valid channel close"
                            ])
                    }
                    logits = context.model(MLXArray([Int32(token)]).reshaped([1, 1]), cache: cache)
                    eval([logits] + cache.flatMap { $0.state })
                    return token
                }
                if token == close {
                    closed = true
                    break
                }
            }
        }
        if !closed && reasoning.profile == Request.forcedCloseReasoningProfile {
            // Budget forcing: end the thought where it stands and answer from it.
            // The close token is the model's own channel delimiter; no text is added.
            logits = context.model(MLXArray([Int32(close)]).reshaped([1, 1]), cache: cache)
            eval([logits] + cache.flatMap { $0.state })
            closed = true
            response["reasoning_forced_close"] = true
        }
        guard closed else {
            throw NSError(
                domain: "AtlasReasoning", code: 6,
                userInfo: [
                    NSLocalizedDescriptionKey:
                        "Reasoning token budget exhausted before natural close"
                ])
        }
        let grammar = try GrammarConstraint(
            tokenizer: tokenizer, jsonSchema: request.schema,
            fastForward: request.fastForward != false, hostTokenizer: context.tokenizer)
        var whitespace = WhitespaceGuard()
        var forced = 0
        while answer.count < request.maxTokens {
            let finished = try autoreleasepool {
                guard
                    let choice = try constrainedToken(
                        logits[0..., -1, 0...], grammar: grammar,
                        vocabularySize: tokenizer.vocabSize,
                        blockWhitespace: whitespace.latched), !stops.contains(choice.token)
                else { return true }
                // Grammar-forced tokens are read in the same forward pass.
                let fed = Array(
                    ([choice.token] + choice.forced).prefix(
                        request.maxTokens - answer.count))
                answer += fed
                forced += fed.count - 1
                for token in fed { whitespace.record(token) }
                logits = context.model(
                    MLXArray(fed.map(Int32.init)).reshaped([1, fed.count]), cache: cache)
                eval([logits] + cache.flatMap { $0.state })
                return false
            }
            if finished { break }
        }
        response["forced_tokens"] = forced
        guard answer.count < request.maxTokens else {
            throw NSError(
                domain: "AtlasReasoning", code: 7,
                userInfo: [NSLocalizedDescriptionKey: "Output token budget exhausted"])
        }
        let text = context.tokenizer.decode(tokenIds: answer)
        guard let body = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]
        else {
            throw NSError(
                domain: "AtlasReasoning", code: 8,
                userInfo: [NSLocalizedDescriptionKey: "Incomplete or invalid constrained output"])
        }
        response["body"] = body
    } catch {
        response["error"] = error.localizedDescription
        response["phase"] = closed ? "answer" : "reasoning"
    }
    response["input_tokens"] = inputCount
    response["output_tokens"] = answer.count
    response["reasoning_tokens"] = reasonCount
    response["reasoning_diagnostics"] = reasoningDiagnostics(reasonTokens)
    response["reasoning_modality_marker_count"] =
        reasonTokens.filter {
            $0 == context.tokenizer.convertTokenToId("<audio|>")
                || $0 == context.tokenizer.convertTokenToId("<image|>")
        }.count
    response["total_generated_tokens"] = reasonCount + answer.count
    response["reasoning_closed"] = closed
    response["reasoning_seconds"] = reasoningSeconds
    response["prefill_seconds"] = prefillSeconds
    response["seconds"] = ProcessInfo.processInfo.systemUptime - started
    response["peak_mlx_bytes"] = Memory.peakMemory
    return response
}

/// A greedy grammar-valid token and the tokens the grammar then forces.
private struct Choice {
    let token: Int
    let forced: [Int]
}

private func constrainedToken(
    _ logits: MLXArray, grammar: GrammarConstraint, vocabularySize: Int,
    blockWhitespace: Bool = false
) throws -> Choice? {
    let mask = try grammar.computeMask()
    if mask.isTerminated { return nil }
    let width = logits.dim(-1)
    var bias = [Float](repeating: -.infinity, count: width)
    guard mask.mask.count * 32 >= min(width, vocabularySize) else {
        throw NSError(domain: "AtlasBatch", code: 6)
    }
    for i in 0..<min(width, vocabularySize) {
        if UInt32(bitPattern: mask.mask[i / 32]) & (UInt32(1) << UInt32(i % 32)) != 0 {
            bias[i] = 0
        }
    }
    if blockWhitespace {
        for id in jsonWhitespaceTokens where id < width { bias[id] = -.infinity }
    }
    let token = (logits.reshaped([width]) + MLXArray(bias)).argMax()
    eval(token)
    let id = token.item(Int.self)
    // With fast-forward on, the grammar has already accepted the forced tokens.
    let commit = try grammar.commitToken(Int32(id))
    return Choice(token: id, forced: commit.tokens.map(Int.init))
}

private func accept(_ choice: Choice?, row: inout DecodeRow, stops: Set<Int>) {
    guard let choice, !stops.contains(choice.token) else {
        row.queue = []
        return
    }
    for (index, token) in ([choice.token] + choice.forced).enumerated() {
        row.tokens.append(token)
        row.whitespace.record(token)
        row.queue.append(token)
        if index > 0 { row.forcedTokens += 1 }
        if row.tokens.count >= row.request.maxTokens {
            row.queue = []
            row.error = "Output token budget exhausted"
            return
        }
    }
}

/// Feeds up to `limit` queued tokens of a lone row in one forward pass and
/// chooses its next token from the last position.
private func soloStep(
    _ row: inout DecodeRow, cache: [KVCache], limit: Int, context: ModelContext,
    tokenizer: GrammarTokenizer, stops: Set<Int>
) throws {
    let count = min(row.queue.count, max(1, limit))
    let fed = Array(row.queue.prefix(count))
    row.queue.removeFirst(count)
    let logits = context.model(MLXArray(fed.map(Int32.init)).reshaped([1, count]), cache: cache)
    row.position += count
    guard row.queue.isEmpty else {
        eval(cache.flatMap { $0.state })
        return
    }
    accept(
        try constrainedToken(
            logits[0..., -1, 0...], grammar: row.grammar, vocabularySize: tokenizer.vocabSize,
            blockWhitespace: row.whitespace.latched),
        row: &row, stops: stops)
}

// Prefill can leave a sliding window oversized, while a decoded row is already
// a ring. Equal absolute offsets therefore do not imply equal physical layouts.
// Reorder each ring chronologically and retain exactly its live window before
// concatenating rows. Keys retain their original rotary positions.
private func normalizeWindows(_ caches: [KVCache]) throws {
    for entry in caches {
        guard let cache = entry as? RotatingKVCache else { continue }
        var meta = cache.metaState
        guard meta.count == 7, let keep = Int(meta[0]), let limit = Int(meta[1]),
            let index = Int(meta[4]), let wrapped = Bool(meta[6]), cache.state.count == 2
        else {
            throw NSError(
                domain: "AtlasBatch", code: 7,
                userInfo: [NSLocalizedDescriptionKey: "Unknown rotating-cache layout"])
        }
        let arrays = cache.state.map { state -> MLXArray in
            var ordered = state
            if index != state.dim(2) {
                if wrapped {
                    ordered = concatenated(
                        [
                            state[.ellipsis, ..<keep, 0...], state[.ellipsis, index..., 0...],
                            state[.ellipsis, keep..<index, 0...],
                        ], axis: 2)
                } else {
                    ordered = state[.ellipsis, ..<index, 0...]
                }
            }
            let excess = ordered.dim(2) - limit
            if excess > 0 {
                ordered = concatenated(
                    [
                        ordered[.ellipsis, ..<keep, 0...],
                        ordered[.ellipsis, (excess + keep)..., 0...],
                    ], axis: 2)
            }
            return ordered
        }
        meta[4] = String(arrays[0].dim(2))
        meta[6] = "false"
        cache.state = arrays
        cache.metaState = meta
    }
}

// Keep merge/removal in one implementation shared by decoding and cache checks.
private func mergeCaches(_ rows: [[KVCache]], into cache: inout [KVCache]) throws {
    guard !rows.isEmpty, rows.allSatisfy({ $0.count == cache.count }) else {
        throw NSError(domain: "AtlasBatch", code: 5)
    }
    for layer in cache.indices {
        let sources = rows.map { $0[layer] }
        guard cache[layer] is KVCacheSimple || cache[layer] is RotatingKVCache,
            sources.allSatisfy({
                $0.offset == sources[0].offset && $0.metaState == sources[0].metaState
                    && $0.state.count == 2
                    && $0.state.map({ Array($0.shape.dropFirst()) })
                        == sources[0].state.map({ Array($0.shape.dropFirst()) })
            })
        else {
            throw NSError(
                domain: "AtlasBatch", code: 5,
                userInfo: [NSLocalizedDescriptionKey: "Incompatible cache positions"])
        }
        cache[layer].state = (0..<2).map { part in
            concatenated(sources.map { $0.state[part] }, axis: 0)
        }
        cache[layer].metaState = sources[0].metaState
    }
    eval(cache.flatMap { $0.state })
}

private func retainCacheRows(_ cache: inout [KVCache], survivors: [Int]) {
    let indices = MLXArray(survivors.map(Int32.init))
    for layer in cache.indices {
        let meta = cache[layer].metaState
        cache[layer].state = cache[layer].state.map { $0.take(indices, axis: 0) }
        cache[layer].metaState = meta
    }
    eval(cache.flatMap { $0.state })
}

private func hasWrappedCache(_ cache: [KVCache]) -> Bool {
    cache.contains { entry in
        entry is RotatingKVCache && entry.metaState.count == 7 && entry.metaState[6] == "true"
    }
}

func cacheSelfTest() throws -> [String: Any] {
    var checked = 0
    var wrappedRowRemovals = 0
    for (keep, limit, offset, ring, index, oversized, expected) in [
        (0, 4, 6, [5, 6, 3, 4], 2, [1, 2, 3, 4, 5, 6], [3, 4, 5, 6]),
        (1, 5, 8, [0, 6, 7, 4, 5], 3, [0, 1, 2, 3, 4, 5, 6, 7], [0, 4, 5, 6, 7]),
    ] {
        for (values, position, wrapped) in [
            (ring, index, true), (oversized, oversized.count, false),
        ] {
            let cache = RotatingKVCache(maxSize: limit, keep: keep)
            var meta = cache.metaState
            meta[3] = String(offset)
            meta[4] = String(position)
            meta[6] = String(wrapped)
            let array = MLXArray(values.map(Float.init)).reshaped([1, 1, values.count, 1])
            cache.state = [array, array + 100]
            cache.metaState = meta
            try normalizeWindows([cache])
            eval(cache.state)
            guard cache.state[0].asArray(Float.self) == expected.map(Float.init),
                cache.offset == offset, cache.metaState[4] == String(limit)
            else {
                throw NSError(
                    domain: "AtlasCacheTest", code: 1,
                    userInfo: [
                        NSLocalizedDescriptionKey: "Normalization changed live token history"
                    ])
            }
            let next = MLXArray([Float(offset + 1)]).reshaped([1, 1, 1, 1])
            _ = cache.update(keys: next, values: next + 100)
            try normalizeWindows([cache])
            eval(cache.state)
            let retained =
                Array(expected.prefix(keep)) + Array(expected.dropFirst(keep + 1)) + [offset + 1]
            guard cache.state[0].asArray(Float.self) == retained.map(Float.init),
                cache.offset == offset + 1
            else { throw NSError(domain: "AtlasCacheTest", code: 2) }
            checked += 1
        }
    }
    // Leave live caches in their physical ring layout, just as decoding does.
    // Normalize only copies for comparisons, remove noncontiguous rows while
    // wrapped, then continue through several more wraps with the survivors.
    for rotating in [false, true] {
        for keep in (rotating ? [0, 1] : [0]) {
            func fresh() -> KVCache {
                rotating ? RotatingKVCache(maxSize: 5, keep: keep) : KVCacheSimple()
            }
            let independent: [KVCache] = [fresh(), fresh(), fresh(), fresh()]
            for (row, cache) in independent.enumerated() {
                let values = MLXArray((0..<8).map { Float(row * 100 + $0) }).reshaped([1, 1, 8, 1])
                _ = cache.update(keys: values, values: values + 1000)
                try normalizeWindows([cache])
            }
            var batch: [KVCache] = [fresh()]
            try mergeCaches(independent.map { [$0] }, into: &batch)
            var active = [0, 1, 2, 3]
            for step in 8..<24 {
                let next = MLXArray(active.map { Float($0 * 100 + step) }).reshaped([
                    active.count, 1, 1, 1,
                ])
                _ = batch[0].update(keys: next, values: next + 1000)
                for row in active {
                    let value = MLXArray([Float(row * 100 + step)]).reshaped([1, 1, 1, 1])
                    _ = independent[row].update(keys: value, values: value + 1000)
                }
                let normalizedBatch = batch.map { $0.copy() }
                try normalizeWindows(normalizedBatch)
                for (index, row) in active.enumerated() {
                    guard batch[0].offset == independent[row].offset,
                        batch[0].metaState == independent[row].metaState
                    else {
                        throw NSError(domain: "AtlasCacheTest", code: 3)
                    }
                    let normalizedRow = independent[row].copy()
                    try normalizeWindows([normalizedRow])
                    let history = Array(0...step)
                    let retained =
                        rotating ? Array(history.prefix(keep)) + history.suffix(5 - keep) : history
                    for part in 0..<2 {
                        let actual = normalizedBatch[0].state[part][index..<(index + 1)]
                        eval(actual, normalizedRow.state[part])
                        let expected = retained.map { Float(row * 100 + $0 + part * 1000) }
                        guard
                            actual.asArray(Float.self)
                                == normalizedRow.state[part].asArray(Float.self),
                            actual.asArray(Float.self) == expected
                        else {
                            throw NSError(
                                domain: "AtlasCacheTest", code: 4,
                                userInfo: [
                                    NSLocalizedDescriptionKey:
                                        "Batched cache differs from independent row"
                                ])
                        }
                    }
                }
                if step == 10 {
                    if rotating {
                        guard hasWrappedCache(batch),
                            Int(batch[0].metaState[4]) != batch[0].state[0].dim(2)
                        else {
                            throw NSError(
                                domain: "AtlasCacheTest", code: 5,
                                userInfo: [
                                    NSLocalizedDescriptionKey:
                                        "Row removal did not exercise a physical ring"
                                ])
                        }
                        wrappedRowRemovals += 2
                    }
                    let survivors = [1, 3]
                    retainCacheRows(&batch, survivors: survivors)
                    active = survivors.map { active[$0] }
                }
            }
            checked += 1
        }
    }
    return [
        "passed": true, "cache_cases": checked, "wrapped_row_removals": wrappedRowRemovals,
        "checks":
            "live chronology, pinned prefix, absolute position, batched equivalence, ring wrap, row removal",
    ]
}

// Each image is prefetched independently. Only caches at the same absolute
// position are combined. No row can attend to another image's context.
func observeBatch(_ requests: [Request], context: ModelContext, tokenizer: GrammarTokenizer)
    async throws -> [String: Any]
{
    guard (1...4).contains(requests.count), context.model is Gemma4Unified else {
        throw NSError(
            domain: "AtlasBatch", code: 1,
            userInfo: [NSLocalizedDescriptionKey: "Expected one to four Gemma image requests"])
    }
    let started = ProcessInfo.processInfo.systemUptime
    var parameters = GenerateParameters(maxTokens: 2048, temperature: 0)
    // Keep text-prefill intermediates bounded on the 16 GiB development Mac.
    // This partitions computation; the full prompt and context remain intact.
    // Image requests retain their original model-selected prefill policy.
    if requests.allSatisfy({ $0.image == nil }) {
        parameters.prefill.stepSize = 128
    }
    var rows: [DecodeRow] = []
    var inputCounts = [Int](repeating: 0, count: requests.count)
    var outputRows = [[String: Any]?](repeating: nil, count: requests.count)
    var prefixStates = [String](repeating: "none", count: requests.count)
    var prefixCounts = [Int](repeating: 0, count: requests.count)
    var stops = context.configuration.eosTokenIds
    if let eos = context.tokenizer.eosTokenId { stops.insert(eos) }
    stops.formUnion(
        context.configuration.extraEOSTokens.compactMap { context.tokenizer.convertTokenToId($0) })
    for (index, request) in requests.enumerated() {
        do {
            let prepared = try await prepareAtlasInput(request, context: context)
            fputs(
                "Atlas prefill \(request.id): \(prepared.text.tokens.size) input tokens\n", stderr)
            guard prepared.text.tokens.size <= 8192 else {
                throw NSError(
                    domain: "AtlasBatch", code: 3,
                    userInfo: [NSLocalizedDescriptionKey: "Input exceeds 8192 tokens"])
            }
            let prefilled = try prefillPrompt(
                prepared, request: request, context: context, parameters: parameters)
            let grammar = try GrammarConstraint(
                tokenizer: tokenizer, jsonSchema: request.schema,
                fastForward: request.fastForward != false, hostTokenizer: context.tokenizer)
            var row = DecodeRow(
                request: request, inputIndex: index, grammar: grammar, cache: prefilled.cache,
                position: prepared.text.tokens.size)
            accept(
                try constrainedToken(
                    prefilled.logits[0..., -1, 0...], grammar: grammar,
                    vocabularySize: tokenizer.vocabSize),
                row: &row, stops: stops)
            eval(row.cache.flatMap { $0.state })
            // Waiting rows keep only their live windows, which bounds memory
            // and is the layout merging needs anyway.
            try normalizeWindows(row.cache)
            eval(row.cache.flatMap { $0.state })
            rows.append(row)
            inputCounts[index] = prepared.text.tokens.size
            prefixStates[index] = prefilled.prefixState
            prefixCounts[index] = prefilled.prefixTokens
        } catch {
            outputRows[index] = [
                "id": request.id, "error": error.localizedDescription, "phase": "prefill",
            ]
        }
    }
    let prefillSeconds = ProcessInfo.processInfo.systemUptime - started
    fputs("Atlas prefills complete in \(prefillSeconds) seconds\n", stderr)
    // Rows join one decoding batch in order of position. The lowest rows
    // decode alone (or together) until they reach the next row's position,
    // then that row's cache is merged in. Tokens decoded while catching up are
    // ordinary output tokens, so no work is spent only on alignment.
    var waiting = rows.indices.filter { rows[$0].active }.sorted {
        rows[$0].position < rows[$1].position
    }
    var rowRemovals = 0
    var wrappedRowRemovals = 0
    var alignedTokens = 0
    var maxActiveWidth = 0
    var mergeWidths: [Int] = []
    var batchedSteps = 0
    var soloPasses = 0
    var active: [Int] = []
    var cache: [KVCache] = []
    func fail(_ indices: [Int], _ error: Error) {
        for index in indices where rows[index].active {
            rows[index].error = error.localizedDescription
            rows[index].queue = []
            rows[index].cache = []
        }
    }
    while !active.isEmpty || !waiting.isEmpty {
        do {
            if active.isEmpty {
                let first = waiting.removeFirst()
                active = [first]
                cache = rows[first].cache
                rows[first].cache = []
            }
            let position = rows[active[0]].position
            let joining = waiting.filter { rows[$0].position == position }
            if !joining.isEmpty {
                waiting.removeAll { joining.contains($0) }
                active += joining
                try normalizeWindows(cache)
                var merged = try context.model.newCache(parameters: parameters)
                try mergeCaches([cache] + joining.map { rows[$0].cache }, into: &merged)
                for index in joining { rows[index].cache = [] }
                cache = merged
                mergeWidths.append(active.count)
            }
            maxActiveWidth = max(maxActiveWidth, active.count)
            let target = waiting.first.map { rows[$0].position }
            while !active.isEmpty, target.map({ rows[active[0]].position < $0 }) ?? true {
                if active.count == 1 {
                    let index = active[0]
                    let limit = target.map { $0 - rows[index].position } ?? Int.max
                    do {
                        try soloStep(
                            &rows[index], cache: cache, limit: limit, context: context,
                            tokenizer: tokenizer, stops: stops)
                    } catch {
                        rows[index].queue = []
                        rows[index].error = error.localizedDescription
                    }
                    soloPasses += 1
                    if target != nil { alignedTokens += 1 }
                    if !rows[index].active { active = [] }
                    continue
                }
                let input = MLXArray(active.map { Int32(rows[$0].queue[0]) }).reshaped([
                    active.count, 1,
                ])
                let logits = context.model(input, cache: cache)
                eval([logits] + cache.flatMap { $0.state })
                batchedSteps += 1
                for (local, index) in active.enumerated() {
                    rows[index].queue.removeFirst()
                    rows[index].position += 1
                    // Grammar-forced tokens are already chosen; feed them next.
                    guard rows[index].queue.isEmpty else { continue }
                    do {
                        let next = try constrainedToken(
                            logits[local..<(local + 1), -1, 0...], grammar: rows[index].grammar,
                            vocabularySize: tokenizer.vocabSize,
                            blockWhitespace: rows[index].whitespace.latched)
                        accept(next, row: &rows[index], stops: stops)
                    } catch {
                        rows[index].queue = []
                        rows[index].error = error.localizedDescription
                    }
                }
                let survivors = active.indices.filter { rows[active[$0]].active }
                if !survivors.isEmpty && survivors.count != active.count {
                    let removed = active.count - survivors.count
                    if hasWrappedCache(cache) { wrappedRowRemovals += removed }
                    retainCacheRows(&cache, survivors: survivors)
                    rowRemovals += removed
                }
                active = survivors.map { active[$0] }
            }
            if active.isEmpty { cache = [] }
        } catch {
            fail(active, error)
            active = []
            cache = []
        }
    }
    for row in rows {
        var result: [String: Any] = [
            "id": row.request.id, "input_tokens": inputCounts[row.inputIndex],
            "output_tokens": row.tokens.count, "forced_tokens": row.forcedTokens,
            "prefix_cache": prefixStates[row.inputIndex],
            "prefix_tokens": prefixCounts[row.inputIndex],
        ]
        if let error = row.error {
            result["error"] = error
        } else {
            let text = context.tokenizer.decode(tokenIds: row.tokens)
            if let body = try? JSONSerialization.jsonObject(with: Data(text.utf8)) {
                result["body"] = body
            } else {
                result["error"] = "Incomplete or invalid constrained output"
                result["raw"] = text
            }
        }
        if row.request.traceTokens == true { result["token_ids"] = row.tokens }
        outputRows[row.inputIndex] = result
    }
    let results = outputRows.enumerated().map { index, value in
        value ?? ["id": requests[index].id, "error": "Missing independent response"]
    }
    return [
        "results": results, "seconds": ProcessInfo.processInfo.systemUptime - started,
        "prefill_seconds": prefillSeconds, "peak_mlx_bytes": Memory.peakMemory,
        "batch_width": requests.count, "decode_group_widths": mergeWidths,
        "row_removals": rowRemovals, "alignment_tokens": alignedTokens,
        "max_active_width": maxActiveWidth, "wrapped_row_removals": wrappedRowRemovals,
        "batched_steps": batchedSteps, "solo_passes": soloPasses,
    ]
}
