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
    enum CodingKeys: String, CodingKey {
        case operation, path, kind, faces, ocr, regions
        case ocrBackend = "ocr_backend"
    }
}
struct TextRegion: Decodable {
    let id: String
    let box: [Double]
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

func scout(_ request: Request, scanner: AtlasFace?, offlineOCR: AtlasOCR?) throws -> [String: Any] {
    guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: request.path) as CFURL, nil),
        let image = CGImageSourceCreateThumbnailAtIndex(
            source, 0,
            [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: 2000,
            ] as CFDictionary)
    else {
        throw NSError(
            domain: "AtlasNative", code: 1,
            userInfo: [NSLocalizedDescriptionKey: "Cannot decode image"])
    }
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
                "ready": "atlas-native-v3", "protocol": 1,
                "ocr_fallback": offlineAvailable ? "tesseract" : "none",
            ])
            var scanner: AtlasFace?
            var offlineOCR: AtlasOCR?
            while let line = readLine() {
                do {
                    guard line.utf8.count <= 1024 * 1024 else {
                        throw NSError(domain: "AtlasNative", code: 2)
                    }
                    let request = try JSONDecoder().decode(Request.self, from: Data(line.utf8))
                    switch request.operation {
                    case "metadata": try await emit(metadata(request))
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
