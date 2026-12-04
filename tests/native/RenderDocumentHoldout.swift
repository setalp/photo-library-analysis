import AppKit
import Foundation

struct Suite: Decodable { let cases: [Case] }
struct Case: Decodable { let image: String; let lines: [String] }
let suite = try JSONDecoder().decode(Suite.self, from: Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1])))
let destination = URL(fileURLWithPath: CommandLine.arguments[2])
try FileManager.default.createDirectory(at: destination, withIntermediateDirectories: true)
for fixture in suite.cases {
    let width = 1600, height = 1100
    let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: width, pixelsHigh: height, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
    NSColor.white.setFill(); NSRect(x: 0, y: 0, width: width, height: height).fill()
    for (index, line) in fixture.lines.enumerated() {
        (line as NSString).draw(in: NSRect(x: 80, y: height - 180 - index * 120, width: width - 160, height: 110), withAttributes: [.font: NSFont.systemFont(ofSize: 40), .foregroundColor: NSColor.black])
    }
    NSGraphicsContext.restoreGraphicsState()
    try bitmap.representation(using: .png, properties: [:])!.write(to: destination.appendingPathComponent(fixture.image))
}
print("Rendered \(suite.cases.count) frozen document cases.")
