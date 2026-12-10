import AppKit
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

// A single offline process produces both immutable scale variants. No map SDK,
// web view, network provider, reverse-geocoder or user-library lookup is used.
private struct MapCoordinate: Codable {
    let latitudeDeg: Double
    let longitudeDeg: Double
}
private struct MapViewport: Decodable {
    let center: MapCoordinate
    let mercatorWidthM: Double
    let mercatorHeightM: Double
}
private struct MapGeometry: Decodable {
    let type: String
    let coordinates: Coordinates
    enum Coordinates: Decodable {
        case point([Double])
        case line([[Double]])
        case polygon([[[Double]]])
        case multipolygon([[[[Double]]]])
        init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let p = try? c.decode([Double].self) {
                self = .point(p)
            } else if let p = try? c.decode([[Double]].self) {
                self = .line(p)
            } else if let p = try? c.decode([[[Double]]].self) {
                self = .polygon(p)
            } else {
                self = .multipolygon(try c.decode([[[[Double]]]].self))
            }
        }
    }
    var paths: [[[Double]]] {
        switch coordinates {
        case .point(let p): [[p]]
        case .line(let p): [p]
        case .polygon(let p): p
        case .multipolygon(let p): p.flatMap { $0 }
        }
    }
    var polygons: [[[[Double]]]] {
        switch coordinates {
        case .polygon(let p) where type == "Polygon": [p]
        case .multipolygon(let p) where type == "MultiPolygon": p
        default: []
        }
    }
}
private struct MapFeature: Decodable {
    let id: String
    let kind: String
    let names: [String: String]
    let geometry: MapGeometry
    var name: String? { names["name:en"] ?? names["name"] }
}
private struct MapStyle: Decodable {
    let schemaVersion: String
    let background: [Double]
    let building: [Double]
    let park: [Double]
    let water: [Double]
    let roadCasing: [Double]
    let road: [Double]
    let text: [Double]
    let marker: [Double]
    let fontSize: Double
}
private struct MapRequest: Decodable {
    let schemaVersion: String
    let renderInputHash: String
    let viewport: MapViewport
    let marker: MapCoordinate?
    let footprint: [MapCoordinate]
    let logicalWidth: Int
    let logicalHeight: Int
    let features: [MapFeature]
    let fontPaths: [String]
    let fontPostscriptName: String
    let stylePath: String
    let outputDirectory: String
    let attribution: [String]
}
private enum MapError: Error { case invalid(String) }

@main
private enum AtlasMap {
    static let radius = 6_378_137.0
    static func main() {
        do {
            if CommandLine.arguments == [CommandLine.arguments[0], "--identity"] {
                print(
                    "{\"schema_version\":\"atlas-map-render-v1\",\"renderer_version\":\"atlas-map-coregraphics-v1\"}"
                )
                return
            }
            guard CommandLine.arguments.count == 2 else {
                throw MapError.invalid("Expected request file")
            }
            let data = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
            guard data.count <= 32 * 1024 * 1024 else { throw MapError.invalid("Request size") }
            let decoder = JSONDecoder()
            decoder.keyDecodingStrategy = .convertFromSnakeCase
            let request = try decoder.decode(MapRequest.self, from: data)
            guard request.schemaVersion == "atlas-map-render-v1",
                request.renderInputHash.count == 64, request.logicalWidth == 360,
                request.logicalHeight == 224, request.features.count <= 20_000,
                request.viewport.mercatorWidthM.isFinite,
                request.viewport.mercatorHeightM.isFinite,
                request.viewport.mercatorWidthM > 0, request.viewport.mercatorHeightM > 0,
                request.fontPaths.count <= 16
            else { throw MapError.invalid("Request contract") }
            for path in request.fontPaths {
                var error: Unmanaged<CFError>?
                guard
                    CTFontManagerRegisterFontsForURL(
                        URL(fileURLWithPath: path) as CFURL, .process, &error)
                else {
                    throw MapError.invalid("Pinned font registration failed")
                }
            }
            guard let font = NSFont(name: request.fontPostscriptName, size: 11) else {
                throw MapError.invalid("Pinned font unavailable")
            }
            let styleData = try Data(contentsOf: URL(fileURLWithPath: request.stylePath))
            guard styleData.count <= 65_536 else { throw MapError.invalid("Style size") }
            let style = try decoder.decode(MapStyle.self, from: styleData)
            guard style.schemaVersion == "atlas-map-style-v1", (10...16).contains(style.fontSize)
            else {
                throw MapError.invalid("Style version or font size")
            }
            for scale in [1, 2] { try render(request, style, font, scale) }
            let response: [String: Any] = [
                "schema_version": request.schemaVersion,
                "render_input_hash": request.renderInputHash,
                "renderer_version": "atlas-map-coregraphics-v1",
                "runtime": ProcessInfo.processInfo.operatingSystemVersionString,
                "font_postscript_name": font.fontName,
            ]
            try JSONSerialization.data(withJSONObject: response, options: [.sortedKeys]).write(
                to: URL(fileURLWithPath: request.outputDirectory).appendingPathComponent(
                    "result.json"), options: .atomic)
        } catch {
            FileHandle.standardError.write(Data("Map render failed: \(error)\n".utf8))
            exit(1)
        }
    }
    static func y(_ latitude: Double) -> Double {
        radius * log(tan(.pi / 4 + latitude * .pi / 360))
    }
    static func color(_ values: [Double]) throws -> CGColor {
        guard values.count == 3, values.allSatisfy({ $0.isFinite && (0...1).contains($0) }) else {
            throw MapError.invalid("Style color")
        }
        return CGColor(red: values[0], green: values[1], blue: values[2], alpha: 1)
    }
    static func render(_ request: MapRequest, _ style: MapStyle, _ registered: NSFont, _ scale: Int)
        throws
    {
        let width = request.logicalWidth
        let height = request.logicalHeight
        guard
            let context = CGContext(
                data: nil, width: width * scale, height: height * scale,
                bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { throw MapError.invalid("Bitmap allocation") }
        context.scaleBy(x: Double(scale), y: Double(scale))
        context.clip(to: CGRect(x: 0, y: 0, width: width, height: height))
        let viewport = request.viewport
        func point(_ p: [Double]) throws -> CGPoint {
            guard p.count == 2, p.allSatisfy(\.isFinite), abs(p[0]) <= 180, abs(p[1]) <= 85.051129
            else {
                throw MapError.invalid("Feature WGS84 coordinate")
            }
            let delta =
                (p[0] - viewport.center.longitudeDeg + 540).truncatingRemainder(dividingBy: 360)
                - 180
            return CGPoint(
                x: Double(width) / 2 + delta * .pi / 180 * radius / viewport.mercatorWidthM
                    * Double(width),
                y: Double(height) / 2 + (y(p[1]) - y(viewport.center.latitudeDeg))
                    / viewport.mercatorHeightM * Double(height))
        }
        func path(_ lines: [[[Double]]], close: Bool) throws {
            context.beginPath()
            for line in lines {
                guard line.count <= 100_000, let first = line.first else {
                    throw MapError.invalid("Feature path")
                }
                context.move(to: try point(first))
                for p in line.dropFirst() { context.addLine(to: try point(p)) }
                if close { context.closePath() }
            }
        }
        context.setFillColor(try color(style.background))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        for kind in ["water", "park", "building", "campus", "street"] {
            for feature in request.features where feature.kind == kind {
                if kind == "street" {
                    try path(feature.geometry.paths, close: false)
                    context.setStrokeColor(try color(style.roadCasing))
                    context.setLineWidth(6)
                    context.strokePath()
                    try path(feature.geometry.paths, close: false)
                    context.setStrokeColor(try color(style.road))
                    context.setLineWidth(4)
                    context.strokePath()
                } else {
                    for polygon in feature.geometry.polygons {
                        try path(polygon, close: true)
                        context.setFillColor(
                            try color(
                                kind == "water"
                                    ? style.water : kind == "park" ? style.park : style.building))
                        context.drawPath(using: .eoFill)
                    }
                }
            }
        }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        let font =
            NSFont(descriptor: registered.fontDescriptor, size: style.fontSize) ?? registered
        let visible = CGRect(x: 4, y: 18, width: width - 8, height: height - 22)
        var labels: [CGRect] = []
        var shownNames = Set<String>()
        let labelOrder = ["street": 0, "neighborhood": 1, "campus": 2, "place": 3, "park": 4]
        let labeledFeatures = request.features.enumerated().sorted {
            let left = labelOrder[$0.element.kind] ?? 5
            let right = labelOrder[$1.element.kind] ?? 5
            return left == right ? $0.offset < $1.offset : left < right
        }
        for (_, feature) in labeledFeatures {
            guard labels.count < 100, let name = feature.name, name.count <= 120 else { continue }
            guard !shownNames.contains(name) else { continue }
            let points = try feature.geometry.paths.flatMap { $0 }.map(point)
            guard let first = points.first else { continue }
            var bounds = CGRect(origin: first, size: CGSize(width: 0.1, height: 0.1))
            for p in points {
                bounds = bounds.union(CGRect(origin: p, size: CGSize(width: 0.1, height: 0.1)))
            }
            let shown = visible.intersection(bounds)
            guard !shown.isNull else { continue }
            let label = NSAttributedString(
                string: name,
                attributes: [
                    .font: font,
                    .foregroundColor: NSColor(cgColor: try color(style.text)) ?? .black,
                ])
            let size = label.size()
            guard size.width <= visible.width else { continue }
            let rect = CGRect(
                x: max(visible.minX, min(visible.maxX - size.width, shown.midX - size.width / 2)),
                y: max(visible.minY, min(visible.maxY - size.height, shown.midY)),
                width: size.width, height: size.height)
            guard !labels.contains(where: { $0.intersects(rect.insetBy(dx: -4, dy: -3)) }) else {
                continue
            }
            NSColor.white.withAlphaComponent(0.88).setFill()
            rect.insetBy(dx: -2, dy: -1).fill()
            label.draw(in: rect)
            labels.append(rect)
            shownNames.insert(name)
        }
        if request.footprint.count >= 3 {
            try path([request.footprint.map { [$0.longitudeDeg, $0.latitudeDeg] }], close: true)
            context.setStrokeColor(try color(style.marker))
            context.setLineWidth(1.5)
            context.setLineDash(phase: 0, lengths: [4, 3])
            context.strokePath()
            context.setLineDash(phase: 0, lengths: [])
        }
        if let marker = request.marker {
            let p = try point([marker.longitudeDeg, marker.latitudeDeg])
            context.setFillColor(CGColor(gray: 1, alpha: 1))
            context.fillEllipse(in: CGRect(x: p.x - 7, y: p.y - 7, width: 14, height: 14))
            context.setFillColor(try color(style.marker))
            context.fillEllipse(in: CGRect(x: p.x - 5, y: p.y - 5, width: 10, height: 10))
        }
        let credit = request.attribution.joined(separator: " · ")
        guard credit.count <= 1024 else { throw MapError.invalid("Attribution size") }
        let footerFont = NSFont(descriptor: registered.fontDescriptor, size: 7) ?? registered
        NSColor.white.withAlphaComponent(0.9).setFill()
        CGRect(x: 0, y: 0, width: width, height: 14).fill()
        NSAttributedString(
            string: credit, attributes: [.font: footerFont, .foregroundColor: NSColor.darkGray]
        ).draw(in: CGRect(x: 4, y: 2, width: width - 8, height: 11))
        guard let image = context.makeImage() else { throw MapError.invalid("Bitmap unavailable") }
        let output = URL(fileURLWithPath: request.outputDirectory).appendingPathComponent(
            "map-\(scale)x.png")
        guard
            let destination = CGImageDestinationCreateWithURL(
                output as CFURL, UTType.png.identifier as CFString, 1, nil)
        else {
            throw MapError.invalid("PNG destination")
        }
        CGImageDestinationAddImage(destination, image, nil)
        guard CGImageDestinationFinalize(destination) else {
            throw MapError.invalid("PNG encoding")
        }
    }
}
