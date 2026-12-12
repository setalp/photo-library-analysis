import AVFoundation
import AppKit
import CoreML
import CryptoKit
import Foundation
import ImageIO
import Vision

struct Request: Decodable {
    let operation: String
    let path: String
    let kind: String?
    let faces: Bool?
    let ocr: Bool?
    let ocrBackend: String?
    let regions: [TextRegion]?
    let sourceHash: String?
    let stages: [String]?
    let orientationPolicy: String?
    let protocolVersion: String?
    let animalManifest: String?
    let animalGeneration: String?
    enum CodingKeys: String, CodingKey {
        case operation, path, kind, faces, ocr, regions
        case ocrBackend = "ocr_backend"
        case sourceHash = "source_hash"
        case stages
        case orientationPolicy = "orientation_policy"
        case protocolVersion = "protocol"
        case animalManifest = "animal_manifest"
        case animalGeneration = "animal_generation"
    }
}
struct TextRegion: Decodable {
    let id: String
    let box: [Double]
}

private struct AnimalModelManifest: Decodable {
    struct File: Decodable {
        let path: String
        let sha256: String
        let bytes: UInt64
    }
    let version: String
    let crop: String
    let preprocessing: String
    let dimensions: Int
    let inputName: String
    let outputName: String
    let package: String
    let files: [File]
    enum CodingKeys: String, CodingKey {
        case version, crop, preprocessing, dimensions, package, files
        case inputName = "input_name"
        case outputName = "output_name"
    }
}

private func fileDigest(_ url: URL) throws -> String {
    let handle = try FileHandle(forReadingFrom: url)
    defer { try? handle.close() }
    var hash = SHA256()
    while let chunk = try handle.read(upToCount: 65536), !chunk.isEmpty { hash.update(data: chunk) }
    return hash.finalize().map { String(format: "%02x", $0) }.joined()
}

/// Experimental provider. Model preparation and calibrated acceptance are engine gates.
private final class AnimalEmbeddingModel {
    let generation: String
    let manifest: AnimalModelManifest
    let model: VNCoreMLModel

    init(path: String, generation: String) throws {
        let url = URL(fileURLWithPath: path).resolvingSymlinksInPath()
        let attributes = try FileManager.default.attributesOfItem(atPath: url.path)
        guard (attributes[.size] as? UInt64 ?? UInt64.max) <= 128 * 1024,
            try fileDigest(url) == generation
        else { throw NSError(domain: "AtlasAnimalManifest", code: 1) }
        manifest = try JSONDecoder().decode(AnimalModelManifest.self, from: Data(contentsOf: url))
        guard manifest.version == "animal-embedding-coreml-1",
            ["body", "head", "masked_body"].contains(manifest.crop),
            manifest.preprocessing == "rgb-224-scale-fill-imagenet-model-normalization-1",
            manifest.dimensions > 0, manifest.dimensions <= 8192,
            !manifest.files.isEmpty, manifest.files.count <= 64
        else { throw NSError(domain: "AtlasAnimalManifest", code: 2) }
        let root = url.deletingLastPathComponent()
        let package = root.appendingPathComponent(manifest.package).resolvingSymlinksInPath()
        guard package.path.hasPrefix(root.path + "/") else {
            throw NSError(domain: "AtlasAnimalManifest", code: 3)
        }
        var total: UInt64 = 0
        var paths = Set<String>()
        for file in manifest.files {
            let full = root.appendingPathComponent(file.path).resolvingSymlinksInPath()
            let attrs = try FileManager.default.attributesOfItem(atPath: full.path)
            let size = attrs[.size] as? UInt64 ?? UInt64.max
            guard full.path.hasPrefix(package.path + "/"), paths.insert(full.path).inserted,
                size == file.bytes, size <= 512 * 1024 * 1024,
                total <= 512 * 1024 * 1024 - size,
                try fileDigest(full) == file.sha256
            else { throw NSError(domain: "AtlasAnimalManifest", code: 4) }
            total += size
        }
        // Reject unpinned package content; Core ML must load exactly the prepared tree.
        guard
            let files = FileManager.default.enumerator(
                at: package, includingPropertiesForKeys: [.isRegularFileKey])
        else {
            throw NSError(domain: "AtlasAnimalManifest", code: 5)
        }
        for case let file as URL in files {
            if try file.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true,
                !paths.contains(file.resolvingSymlinksInPath().path)
            {
                throw NSError(domain: "AtlasAnimalManifest", code: 6)
            }
        }
        let compiled = try MLModel.compileModel(at: package)
        defer { try? FileManager.default.removeItem(at: compiled) }
        let configuration = MLModelConfiguration()
        configuration.computeUnits = .cpuAndGPU
        let loaded = try MLModel(contentsOf: compiled, configuration: configuration)
        guard
            let input = loaded.modelDescription.inputDescriptionsByName[manifest.inputName]?
                .imageConstraint,
            input.pixelsWide == 224, input.pixelsHigh == 224,
            loaded.modelDescription.outputDescriptionsByName[manifest.outputName]?
                .multiArrayConstraint != nil
        else { throw NSError(domain: "AtlasAnimalManifest", code: 7) }
        model = try VNCoreMLModel(for: loaded)
        self.generation = generation
    }

    func embed(_ image: CGImage) throws -> [Double] {
        let request = VNCoreMLRequest(model: model)
        request.imageCropAndScaleOption = .scaleFill
        try VNImageRequestHandler(cgImage: image).perform([request])
        guard
            let output = (request.results as? [VNCoreMLFeatureValueObservation])?.first(where: {
                $0.featureName == manifest.outputName
            })?.featureValue.multiArrayValue, output.count == manifest.dimensions
        else {
            throw NSError(domain: "AtlasAnimalEmbedding", code: 1)
        }
        let values = (0..<output.count).map { output[$0].doubleValue }
        let norm = sqrt(values.reduce(0) { $0 + $1 * $1 })
        guard values.allSatisfy(\.isFinite), norm.isFinite, norm > 1e-12 else {
            throw NSError(domain: "AtlasAnimalEmbedding", code: 2)
        }
        return values.map { $0 / norm }
    }
}

private func animalEmbeddings(_ request: Request, cache: inout AnimalEmbeddingModel?) throws
    -> [String: Any]
{
    guard let path = request.animalManifest, let generation = request.animalGeneration,
        generation.count == 64, request.orientationPolicy == "exif-once",
        let source = request.sourceHash, source.count == 64,
        let regions = request.regions, !regions.isEmpty, regions.count <= 16,
        Set(regions.map(\.id)).count == regions.count,
        try fileDigest(URL(fileURLWithPath: request.path)) == source
    else { throw NSError(domain: "AtlasAnimalEmbedding", code: 3) }
    if cache?.generation != generation {
        cache = try AnimalEmbeddingModel(path: path, generation: generation)
    }
    guard let adapter = cache else { throw NSError(domain: "AtlasAnimalEmbedding", code: 4) }
    // Masked-body experiments need an explicit independently validated mask provider.
    guard adapter.manifest.crop != "masked_body" else {
        return [
            "status": "unavailable", "reason": "validated_mask_provider_not_prepared",
            "generation": generation,
        ]
    }
    let image = try orientedScoutImage(request.path)
    var rows: [[String: Any]] = []
    for region in regions {
        let b = region.box
        guard b.count == 4, b.allSatisfy({ $0.isFinite && (0...1).contains($0) }),
            b[2] > 0, b[3] > 0, b[0] + b[2] <= 1.000001, b[1] + b[3] <= 1.000001
        else { throw NSError(domain: "AtlasAnimalEmbedding", code: 5) }
        let rect = CGRect(
            x: b[0] * Double(image.width), y: b[1] * Double(image.height),
            width: b[2] * Double(image.width), height: b[3] * Double(image.height)
        ).integral
            .intersection(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        guard let crop = image.cropping(to: rect) else {
            throw NSError(domain: "AtlasAnimalEmbedding", code: 6)
        }
        rows.append(["id": region.id, "vector": try adapter.embed(crop), "box": b])
    }
    return [
        "status": "complete", "schema_version": "animal-embedding-coreml-1",
        "generation": generation, "source_hash": source, "orientation_policy": "exif-once",
        "width": image.width, "height": image.height, "embeddings": rows,
    ]
}

func emit(_ value: Any) throws {
    var data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
    data.append(10)
    try FileHandle.standardOutput.write(contentsOf: data)
}

func clean(_ value: Any) -> Any {
    switch value {
    case let d as [String: Any]: return d.mapValues(clean)
    case let a as [Any]: return a.map(clean)
    case let s as String: return s
    case let n as NSNumber: return n
    default: return String(describing: value)
    }
}

func metadata(_ request: Request) async throws -> [String: Any] {
    var values: [[String: Any]] = []
    var warnings: [String] = []
    func add(_ field: String, _ value: Any) {
        values.append(["source": "apple-native", "field": field, "value": clean(value)])
    }
    let url = URL(fileURLWithPath: request.path)
    if request.kind == "video" {
        let asset = AVURLAsset(url: url)
        let duration = try await asset.load(.duration)
        if duration.seconds.isFinite { add("duration_seconds", duration.seconds) }
        let items = try await asset.load(.metadata)
        for item in items {
            if let value = try await item.load(.value) {
                add(
                    "video_metadata:\(item.identifier?.rawValue ?? item.commonKey?.rawValue ?? "unknown")",
                    value)
            }
        }
        let tracks = try await asset.loadTracks(withMediaType: .video)
        if let track = tracks.first {
            let size = try await track.load(.naturalSize)
            add("width", size.width)
            add("height", size.height)
        }
        warnings.append(
            "Video metadata retained; video content and capture-time semantics are not inferred")
    } else if let source = CGImageSourceCreateWithURL(url as CFURL, nil),
        let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [String: Any]
    {
        add("container_properties", properties)
        for (native, field) in [
            (kCGImagePropertyPixelWidth, "width"), (kCGImagePropertyPixelHeight, "height"),
            (kCGImagePropertyOrientation, "orientation"),
        ] {
            if let value = properties[native as String] { add(field, value) }
        }
        if let maker = properties[kCGImagePropertyMakerAppleDictionary as String] as? [String: Any],
            let id = maker["17"]
        {
            add("live_photo_identifier", id)
        }
    } else {
        warnings.append(
            "Image I/O could not read this container; no pixel or metadata fields invented")
    }
    return ["values": values, "warnings": warnings, "extraction": "atlas-native-v1"]
}

func recognizeText(_ image: CGImage, correction: Bool) throws -> (
    observations: [VNRecognizedTextObservation], method: String
) {
    func request(_ raster: CGImage, cpuOnly: Bool) throws -> [VNRecognizedTextObservation] {
        let task = VNRecognizeTextRequest()
        task.recognitionLevel = .accurate
        task.automaticallyDetectsLanguage = true
        task.usesLanguageCorrection = correction
        if cpuOnly {
            for (stage, devices) in try task.supportedComputeStageDevices {
                if let cpu = devices.first(where: { device in
                    if case .cpu = device { return true }
                    return false
                }) {
                    task.setComputeDevice(cpu, for: stage)
                }
            }
        }
        try VNImageRequestHandler(cgImage: raster).perform([task])
        return task.results ?? []
    }

    do {
        return (try request(image, cpuOnly: false), "apple-vision-accurate")
    } catch {
        // Try a normalized raster for decode/compute issues. If both paths
        // fail, report the original Vision error domain to the engine.
        let primary = error
        guard
            let rgb = CGContext(
                data: nil, width: image.width, height: image.height, bitsPerComponent: 8,
                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
            )
        else { throw primary }
        let bounds = CGRect(x: 0, y: 0, width: image.width, height: image.height)
        rgb.setFillColor(CGColor(gray: 1, alpha: 1))
        rgb.fill(bounds)
        rgb.draw(image, in: bounds)
        guard let normalized = rgb.makeImage() else { throw primary }
        do {
            return (try request(normalized, cpuOnly: true), "apple-vision-accurate-rgb-cpu")
        } catch {
            throw primary
        }
    }
}

func orientedScoutImage(_ path: String) throws -> CGImage {
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
        let image = CGImageSourceCreateThumbnailAtIndex(
            source, 0,
            [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 3000,
            ] as CFDictionary)
    else {
        throw NSError(
            domain: "AtlasNative", code: 1,
            userInfo: [NSLocalizedDescriptionKey: "Cannot decode image"])
    }
    return image
}

func scout(_ request: Request, scanner: AtlasFace?, offlineOCR: AtlasOCR?) throws -> [String: Any] {
    let image = try orientedScoutImage(request.path)
    var texts: [[String: Any]] = []
    var faces: [[String: Any]] = []
    var ocrMethod = "apple-vision-accurate"
    func box(_ rect: CGRect) -> [Double] { [rect.minX, 1 - rect.maxY, rect.width, rect.height] }
    if request.ocr == true {
        if request.ocrBackend == "tesseract" {
            guard let offlineOCR else {
                throw NSError(
                    domain: "AtlasOCRFallback", code: 5,
                    userInfo: [NSLocalizedDescriptionKey: "Bundled offline OCR is unavailable"])
            }
            let rows = try JSONSerialization.jsonObject(with: offlineOCR.read(image))
            guard let decoded = rows as? [[String: Any]] else {
                throw NSError(domain: "AtlasOCRFallback", code: 6)
            }
            texts = decoded
            ocrMethod = "tesseract-5.5.1-hin-eng"
        } else {
            let textResult = try recognizeText(image, correction: true)
            ocrMethod = textResult.method
            for observation in textResult.observations {
                guard let text = observation.topCandidates(1).first else { continue }
                texts.append([
                    "text": text.string, "confidence": text.confidence,
                    "box": box(observation.boundingBox),
                ])
            }
        }
    }
    if request.faces == true {
        guard let scanner else {
            throw NSError(
                domain: "AtlasNative", code: 3,
                userInfo: [NSLocalizedDescriptionKey: "Face models unavailable"])
        }
        faces =
            try JSONSerialization.jsonObject(with: scanner.inspect(image)) as? [[String: Any]] ?? []
    }
    return [
        "width": image.width, "height": image.height, "ocr": texts, "faces": faces,
        "face_method": "yunet-sface-development-1", "ocr_method": ocrMethod,
        "coordinate_space": "normalized-oriented-top-left",
    ]
}

private func animalDetections(_ image: CGImage) throws -> [String: Any] {
    let task = VNRecognizeAnimalsRequest()
    task.revision = VNRecognizeAnimalsRequestRevision2
    let supported = try task.supportedIdentifiers().map(\.rawValue)
    do {
        try VNImageRequestHandler(cgImage: image).perform([task])
    } catch {
        // Keep the OS request revision fixed while allowing an explicit CPU fallback.
        for (stage, devices) in try task.supportedComputeStageDevices {
            if let cpu = devices.first(where: {
                if case .cpu = $0 { return true }
                return false
            }) {
                task.setComputeDevice(cpu, for: stage)
            }
        }
        try VNImageRequestHandler(cgImage: image).perform([task])
    }
    var rows: [[String: Any]] = []
    for observation in (task.results ?? []).prefix(64) {
        let rect = observation.boundingBox
        let labels = observation.labels.filter { supported.contains($0.identifier) }
            .prefix(2).map {
                ["species": $0.identifier.lowercased(), "score": $0.confidence] as [String: Any]
            }
        guard !labels.isEmpty else { continue }
        // Vision can return an edge a few ulps beyond 1; normalize arithmetic
        // roundoff before emitting the strict shared top-left contract.
        let x = max(0, min(1, rect.minX))
        let y = max(0, min(1, 1 - rect.maxY))
        let box = [x, y, min(1 - x, rect.width), min(1 - y, rect.height)]
        guard box.allSatisfy(\.isFinite), box[2] > 0, box[3] > 0 else { continue }
        let cropRect = CGRect(
            x: box[0] * Double(image.width), y: box[1] * Double(image.height),
            width: box[2] * Double(image.width), height: box[3] * Double(image.height)
        ).integral
            .intersection(CGRect(x: 0, y: 0, width: image.width, height: image.height))
        var thumbnail = ""
        if let crop = image.cropping(to: cropRect) {
            let ratio = min(1, 160.0 / Double(max(crop.width, crop.height)))
            if let context = CGContext(
                data: nil, width: max(1, Int(Double(crop.width) * ratio)),
                height: max(1, Int(Double(crop.height) * ratio)), bitsPerComponent: 8,
                bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
            {
                context.draw(
                    crop, in: CGRect(x: 0, y: 0, width: context.width, height: context.height))
                if let small = context.makeImage(),
                    let bytes = NSBitmapImageRep(cgImage: small).representation(
                        using: .jpeg, properties: [.compressionFactor: 0.75])
                {
                    thumbnail = bytes.base64EncodedString()
                }
            }
        }
        rows.append([
            "box": box, "species_candidates": labels,
            "detection_confidence": observation.confidence, "scene_status": "unknown",
            "individual_identity": "unavailable", "thumbnail": thumbnail,
        ])
    }
    return [
        "animals": rows,
        "detector_version":
            "apple-vision-animals-r2/\(ProcessInfo.processInfo.operatingSystemVersionString)",
        "supported_species": supported, "request_revision": task.revision,
    ]
}

private func scoutMultistage(
    _ request: Request, resources: URL,
    scanner: inout AtlasFace?, offlineOCR: inout AtlasOCR?, offlineModels: URL,
    offlineAvailable: Bool
) throws -> [String: Any] {
    guard request.protocolVersion == "atlas-native-multistage-1",
        request.orientationPolicy == "exif-once", let sourceHash = request.sourceHash,
        sourceHash.count == 64, let stages = request.stages, !stages.isEmpty,
        stages.count <= 3, Set(stages).count == stages.count,
        stages.allSatisfy({ ["faces", "ocr", "animals"].contains($0) })
    else {
        throw NSError(
            domain: "AtlasNativeContract", code: 1,
            userInfo: [NSLocalizedDescriptionKey: "Invalid multi-stage request"])
    }
    let handle = try FileHandle(forReadingFrom: URL(fileURLWithPath: request.path))
    defer { try? handle.close() }
    var hasher = SHA256()
    while let data = try handle.read(upToCount: 1024 * 1024), !data.isEmpty {
        hasher.update(data: data)
    }
    guard hasher.finalize().map({ String(format: "%02x", $0) }).joined() == sourceHash else {
        throw NSError(
            domain: "AtlasNativeContract", code: 2,
            userInfo: [NSLocalizedDescriptionKey: "Source hash mismatch"])
    }
    let image = try orientedScoutImage(request.path)
    var results: [String: Any] = [:]
    for stage in stages {
        do {
            var payload: [String: Any]
            let schema: String
            switch stage {
            case "faces":
                if scanner == nil {
                    scanner = try AtlasFace(
                        directory: resources.appendingPathComponent("FaceModels").path)
                }
                let faces = try JSONSerialization.jsonObject(with: scanner!.inspect(image))
                payload = ["faces": faces, "face_method": "yunet-sface-development-1"]
                schema = "faces-1"
            case "ocr":
                var rows: [[String: Any]] = []
                var method: String
                do {
                    let text = try recognizeText(image, correction: true)
                    method = text.method
                    for observation in text.observations {
                        guard let value = observation.topCandidates(1).first else { continue }
                        let b = observation.boundingBox
                        rows.append([
                            "text": value.string, "confidence": value.confidence,
                            "box": [b.minX, 1 - b.maxY, b.width, b.height],
                        ])
                    }
                } catch {
                    guard offlineAvailable else { throw error }
                    if offlineOCR == nil {
                        offlineOCR = try AtlasOCR(directory: offlineModels.path)
                    }
                    guard
                        let decoded = try JSONSerialization.jsonObject(
                            with: offlineOCR!.read(image)) as? [[String: Any]]
                    else {
                        throw NSError(domain: "AtlasOCRFallback", code: 6)
                    }
                    rows = decoded
                    method = "tesseract-5.5.1-hin-eng"
                }
                payload = ["ocr": rows, "ocr_method": method]
                schema = "ocr-1"
            default:
                guard
                    VNRecognizeAnimalsRequest.supportedRevisions.contains(
                        VNRecognizeAnimalsRequestRevision2)
                else {
                    results[stage] = [
                        "status": "unavailable", "reason": "animal_request_revision_2_unavailable",
                    ]
                    continue
                }
                payload = try animalDetections(image)
                schema = "animal-detections-1"
            }
            results[stage] = ["status": "complete", "schema_version": schema, "payload": payload]
        } catch {
            let error = error as NSError
            results[stage] = [
                "status": "failed", "error": error.localizedDescription,
                "error_domain": error.domain,
            ]
        }
    }
    return [
        "protocol": "atlas-native-multistage-1", "source_hash": sourceHash,
        "orientation_policy": "exif-once", "coordinate_space": "normalized-oriented-top-left",
        "width": image.width, "height": image.height, "stages": results,
    ]
}

private func verifiedOfflineModels(_ directory: URL) -> Bool {
    let checks = [
        "eng.traineddata": "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2",
        "hin.traineddata": "4c73ffc59d497c186b19d1e90f5d721d678ea6b2e277b719bee4e2af12271825",
    ]
    return checks.allSatisfy { file, digest in
        guard
            let data = try? Data(
                contentsOf: directory.appendingPathComponent(file), options: .mappedIfSafe)
        else { return false }
        return SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() == digest
    }
}

func verifyText(_ request: Request) throws -> [String: Any] {
    guard let regions = request.regions, (1...2).contains(regions.count),
        let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: request.path) as CFURL, nil),
        let image = CGImageSourceCreateThumbnailAtIndex(
            source, 0,
            [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 4000,
            ] as CFDictionary)
    else {
        throw NSError(
            domain: "AtlasTextVerification", code: 1,
            userInfo: [
                NSLocalizedDescriptionKey: "Expected one or two source regions and a readable image"
            ])
    }
    var results: [[String: Any]] = []
    for region in regions {
        let b = region.box
        guard b.count == 4, b.allSatisfy({ $0.isFinite && $0 >= 0 && $0 <= 1 }), b[2] > 0, b[3] > 0,
            b[0] + b[2] <= 1.000001, b[1] + b[3] <= 1.000001
        else {
            throw NSError(
                domain: "AtlasTextVerification", code: 2,
                userInfo: [NSLocalizedDescriptionKey: "Invalid source region"])
        }
        let padding = max(6, min(32, b[3] * Double(image.height) * 0.35)).rounded()
        let rect = CGRect(
            x: b[0] * Double(image.width), y: b[1] * Double(image.height),
            width: b[2] * Double(image.width), height: b[3] * Double(image.height)
        ).insetBy(dx: -padding, dy: -padding).intersection(
            CGRect(x: 0, y: 0, width: image.width, height: image.height)
        ).integral
        guard let crop = image.cropping(to: rect) else {
            throw NSError(domain: "AtlasTextVerification", code: 3)
        }
        guard
            let pixels = CGContext(
                data: nil, width: crop.width, height: crop.height, bitsPerComponent: 8,
                bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw NSError(domain: "AtlasTextVerification", code: 4) }
        pixels.setFillColor(CGColor(gray: 1, alpha: 1))
        pixels.fill(CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
        pixels.interpolationQuality = .none
        pixels.draw(crop, in: CGRect(x: 0, y: 0, width: crop.width, height: crop.height))
        guard let cropImage = pixels.makeImage() else {
            throw NSError(domain: "AtlasTextVerification", code: 5)
        }
        var variants: [[String: Any]] = []
        for correction in [false, true] {
            let textResult = try recognizeText(cropImage, correction: correction)
            let rows = textResult.observations.compactMap { observation -> [String: Any]? in
                guard let candidate = observation.topCandidates(1).first else { return nil }
                return ["text": candidate.string, "confidence": candidate.confidence]
            }
            variants.append(["language_correction": correction, "rows": rows])
        }
        results.append([
            "id": region.id, "source_box": b,
            "crop_box": [
                rect.minX / Double(image.width), rect.minY / Double(image.height),
                rect.width / Double(image.width), rect.height / Double(image.height),
            ], "variants": variants,
        ])
    }
    return [
        "method": "atlas-native-text-crop-1", "maximum_image_dimension": 4000,
        "rescaled_crop": false, "regions": results,
    ]
}

@main struct AtlasNative {
    static func main() async {
        let parent = getppid()
        let watchdog = DispatchSource.makeTimerSource(queue: .global(qos: .utility))
        watchdog.schedule(deadline: .now() + 1, repeating: 1)
        watchdog.setEventHandler { @Sendable [parent] in if getppid() != parent { _exit(0) } }
        watchdog.resume()
        do {
            let resources = URL(fileURLWithPath: CommandLine.arguments[0])
                .deletingLastPathComponent()
            let offlineModels = resources.appendingPathComponent("OCRModels")
            let offlineAvailable = verifiedOfflineModels(offlineModels)
            try emit([
                "ready": "atlas-native-v4", "protocol": 2,
                "capabilities": [
                    "scout-multistage-v1", "animal-detections-1", "animal-embedding-coreml-1",
                ],
                "ocr_fallback": offlineAvailable ? "tesseract" : "none",
            ])
            var scanner: AtlasFace?
            var offlineOCR: AtlasOCR?
            var animalModel: AnimalEmbeddingModel?
            while let line = readLine() {
                do {
                    guard line.utf8.count <= 1024 * 1024 else {
                        throw NSError(domain: "AtlasNative", code: 2)
                    }
                    let request = try JSONDecoder().decode(Request.self, from: Data(line.utf8))
                    switch request.operation {
                    case "metadata": try await emit(metadata(request))
                    case "animal-embed":
                        try emit(
                            autoreleasepool { try animalEmbeddings(request, cache: &animalModel) })
                    case "scout-multistage":
                        try emit(
                            autoreleasepool {
                                try scoutMultistage(
                                    request, resources: resources,
                                    scanner: &scanner, offlineOCR: &offlineOCR,
                                    offlineModels: offlineModels, offlineAvailable: offlineAvailable
                                )
                            })
                    case "scout":
                        if request.faces == true && scanner == nil {
                            let models = resources.appendingPathComponent("FaceModels")
                            scanner = try AtlasFace(directory: models.path)
                        }
                        if request.ocrBackend == "tesseract", request.ocr == true,
                            offlineAvailable, offlineOCR == nil
                        {
                            offlineOCR = try AtlasOCR(directory: offlineModels.path)
                        }
                        try emit(
                            autoreleasepool {
                                try scout(request, scanner: scanner, offlineOCR: offlineOCR)
                            })
                    case "verify-ocr": try emit(autoreleasepool { try verifyText(request) })
                    default: try emit(["error": "Unknown operation"])
                    }
                } catch {
                    let failure = error as NSError
                    try emit([
                        "error": failure.localizedDescription, "error_domain": failure.domain,
                    ])
                }
            }
        } catch {
            fputs("AtlasNative: \(error.localizedDescription)\n", stderr)
            exit(1)
        }
    }
}
