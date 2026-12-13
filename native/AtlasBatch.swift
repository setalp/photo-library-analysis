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
    var next: Int?
    var error: String?
    var whitespace = WhitespaceGuard()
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
    let input = UserInput(
        chat: [.user(request.fullPrompt, images: images)], processing: .init(resize: nil),
        additionalContext: ["enable_thinking": request.reasoning != nil])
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
        let cache = try context.model.newCache(parameters: parameters)
        var logits: MLXArray
        switch try context.model.prepare(
            prepared, cache: cache, state: nil, prefill: parameters.prefill)
        {
        case .logits(let output): logits = output.logits
        case .tokens(let remaining):
            logits = context.model(remaining.tokens.reshaped([1, -1]), cache: cache)
        }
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
            fastForward: false, hostTokenizer: context.tokenizer)
        var whitespace = WhitespaceGuard()
        while answer.count < request.maxTokens {
            let finished = try autoreleasepool {
                guard
                    let token = try constrainedToken(
                        logits[0..., -1, 0...], grammar: grammar,
                        vocabularySize: tokenizer.vocabSize,
                        blockWhitespace: whitespace.latched), !stops.contains(token)
                else { return true }
                answer.append(token)
                whitespace.record(token)
                logits = context.model(MLXArray([Int32(token)]).reshaped([1, 1]), cache: cache)
                eval([logits] + cache.flatMap { $0.state })
                return false
            }
            if finished { break }
        }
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

private func constrainedToken(
    _ logits: MLXArray, grammar: GrammarConstraint, vocabularySize: Int,
    blockWhitespace: Bool = false
) throws -> Int? {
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
    _ = try grammar.commitToken(Int32(id))
    return id
}

private func accept(_ token: Int?, row: inout DecodeRow, stops: Set<Int>) {
    guard let token, !stops.contains(token) else {
        row.next = nil
        return
    }
    row.tokens.append(token)
    row.whitespace.record(token)
    if row.tokens.count >= row.request.maxTokens {
        row.next = nil
        row.error = "Output token budget exhausted"
    } else {
        row.next = token
    }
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
                    && $0.state.map(\.shape) == sources[0].state.map(\.shape)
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
            let cache = try context.model.newCache(parameters: parameters)
            let logits: MLXArray
            switch try context.model.prepare(
                prepared, cache: cache, state: nil, prefill: parameters.prefill)
            {
            case .logits(let output): logits = output.logits
            case .tokens(let remaining):
                logits = context.model(remaining.tokens.reshaped([1, -1]), cache: cache)
            }
            let grammar = try GrammarConstraint(
                tokenizer: tokenizer, jsonSchema: request.schema, fastForward: false,
                hostTokenizer: context.tokenizer)
            var row = DecodeRow(
                request: request, inputIndex: index, grammar: grammar, cache: cache,
                position: prepared.text.tokens.size)
            accept(
                try constrainedToken(
                    logits[0..., -1, 0...], grammar: grammar, vocabularySize: tokenizer.vocabSize),
                row: &row, stops: stops)
            eval(cache.flatMap { $0.state })
            rows.append(row)
            inputCounts[index] = prepared.text.tokens.size
        } catch {
            outputRows[index] = [
                "id": request.id, "error": error.localizedDescription, "phase": "prefill",
            ]
        }
    }
    let prefillSeconds = ProcessInfo.processInfo.systemUptime - started
    fputs("Atlas prefills complete in \(prefillSeconds) seconds\n", stderr)
    // Do not decode whole responses just to equalize long OCR contexts.
    // Nearby positions can be aligned with at most 32 generated tokens per row.
    // Wider gaps form separate independent decoding groups with the same model.
    var groups: [[Int]] = []
    for index in rows.indices.sorted(by: { rows[$0].position < rows[$1].position }) {
        if let first = groups.last?.first, rows[index].position - rows[first].position <= 32 {
            groups[groups.count - 1].append(index)
        } else {
            groups.append([index])
        }
    }
    var rowRemovals = 0
    var wrappedRowRemovals = 0
    var alignedTokens = 0
    var maxActiveWidth = 0
    for group in groups {
        do {
            let position = group.map { rows[$0].position }.max() ?? 0
            for index in group {
                while rows[index].position < position, let token = rows[index].next {
                    let logits = context.model(
                        MLXArray([Int32(token)]).reshaped([1, 1]), cache: rows[index].cache)
                    let next = try constrainedToken(
                        logits[0..., -1, 0...], grammar: rows[index].grammar,
                        vocabularySize: tokenizer.vocabSize,
                        blockWhitespace: rows[index].whitespace.latched)
                    alignedTokens += 1
                    rows[index].position += 1
                    accept(next, row: &rows[index], stops: stops)
                }
            }
            var active = group.filter { rows[$0].next != nil }
            maxActiveWidth = max(maxActiveWidth, active.count)
            fputs("Atlas alignment complete: \(active.count) active rows\n", stderr)
            if !active.isEmpty {
                for index in active { try normalizeWindows(rows[index].cache) }
                var cache = try context.model.newCache(parameters: parameters)
                try mergeCaches(active.map { rows[$0].cache }, into: &cache)
                for i in group { rows[i].cache = [] }
                while !active.isEmpty {
                    let input = MLXArray(active.map { Int32(rows[$0].next!) }).reshaped([
                        active.count, 1,
                    ])
                    let logits = context.model(input, cache: cache)
                    eval([logits] + cache.flatMap { $0.state })
                    for (local, index) in active.enumerated() {
                        do {
                            let next = try constrainedToken(
                                logits[local..<(local + 1), -1, 0...], grammar: rows[index].grammar,
                                vocabularySize: tokenizer.vocabSize,
                                blockWhitespace: rows[index].whitespace.latched)
                            accept(next, row: &rows[index], stops: stops)
                        } catch {
                            rows[index].next = nil
                            rows[index].error = error.localizedDescription
                        }
                    }
                    let survivors = active.indices.filter { rows[active[$0]].next != nil }
                    if !survivors.isEmpty && survivors.count != active.count {
                        let removed = active.count - survivors.count
                        if hasWrappedCache(cache) { wrappedRowRemovals += removed }
                        retainCacheRows(&cache, survivors: survivors)
                        rowRemovals += removed
                    }
                    active = survivors.map { active[$0] }
                }
            }
        } catch {
            for index in group where rows[index].next != nil {
                rows[index].error = error.localizedDescription
                rows[index].next = nil
                rows[index].cache = []
            }
        }
    }
    for row in rows {
        var result: [String: Any] = [
            "id": row.request.id, "input_tokens": inputCounts[row.inputIndex],
            "output_tokens": row.tokens.count,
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
        "batch_width": requests.count, "decode_group_widths": groups.map(\.count),
        "row_removals": rowRemovals, "alignment_tokens": alignedTokens,
        "max_active_width": maxActiveWidth, "wrapped_row_removals": wrappedRowRemovals,
    ]
}
