import AppKit
import ImageIO
import UniformTypeIdentifiers

// A generated non-animal raster verifies orientation and zero-detection behavior.
// It provides no animal accuracy evidence.
let output = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
let image = NSImage(size: NSSize(width: 320, height: 200))
image.lockFocus()
NSColor.white.setFill()
NSRect(x: 0, y: 0, width: 320, height: 200).fill()
for (rect, color) in [
    (NSRect(x: 0, y: 0, width: 32, height: 32), NSColor.red),
    (NSRect(x: 288, y: 0, width: 32, height: 32), NSColor.green),
    (NSRect(x: 0, y: 168, width: 32, height: 32), NSColor.blue),
    (NSRect(x: 288, y: 168, width: 32, height: 32), NSColor.black),
] { color.setFill(); rect.fill() }
("Fictional fixture" as NSString).draw(at: NSPoint(x: 42, y: 90), withAttributes: [
    .font: NSFont.systemFont(ofSize: 24), .foregroundColor: NSColor.black,
])
image.unlockFocus()
let raster = image.cgImage(forProposedRect: nil, context: nil, hints: nil)!
for orientation in 1...8 {
    let url = output.appendingPathComponent("orientation-\(orientation).jpg")
    let destination = CGImageDestinationCreateWithURL(url as CFURL, UTType.jpeg.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(destination, raster, [kCGImagePropertyOrientation: orientation] as CFDictionary)
    precondition(CGImageDestinationFinalize(destination))
}
