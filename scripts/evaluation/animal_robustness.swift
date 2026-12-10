import CoreGraphics
// Engineering augmentations of an explicitly supplied public image; no identity ground truth.
import Foundation
import ImageIO
import UniformTypeIdentifiers

let source = CGImageSourceCreateWithURL(
    URL(fileURLWithPath: CommandLine.arguments[1]) as CFURL, nil)!
let original = CGImageSourceCreateImageAtIndex(source, 0, nil)!
let output = URL(fileURLWithPath: CommandLine.arguments[2], isDirectory: true)
let size = 224
func raster(_ image: CGImage, flip: Bool = false) -> [UInt8] {
    var data = [UInt8](repeating: 255, count: size * size * 4)
    data.withUnsafeMutableBytes { bytes in
        let c = CGContext(
            data: bytes.baseAddress, width: size, height: size, bitsPerComponent: 8,
            bytesPerRow: size * 4, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)!
        c.interpolationQuality = .high
        if flip {
            c.translateBy(x: CGFloat(size), y: 0)
            c.scaleBy(x: -1, y: 1)
        }
        c.draw(image, in: CGRect(x: 0, y: 0, width: size, height: size))
    }
    return data
}
func save(_ data: [UInt8], _ name: String, jpeg: Bool = false) {
    let provider = CGDataProvider(data: Data(data) as CFData)!
    let image = CGImage(
        width: size, height: size, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: size * 4,
        space: CGColorSpaceCreateDeviceRGB(),
        bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
        provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
    let url = output.appendingPathComponent(name + (jpeg ? ".jpg" : ".png"))
    let dest = CGImageDestinationCreateWithURL(
        url as CFURL, jpeg ? UTType.jpeg.identifier as CFString : UTType.png.identifier as CFString,
        1, nil)!
    CGImageDestinationAddImage(
        dest, image, jpeg ? [kCGImageDestinationLossyCompressionQuality: 0.35] as CFDictionary : nil
    )
    precondition(CGImageDestinationFinalize(dest))
}
let base = raster(original)
save(base, "cat_base")
save(base, "cat_jpeg35", jpeg: true)
save(raster(original, flip: true), "cat_mirror")
for amount in [0.05, 0.15] {
    let rect = CGRect(
        x: Double(original.width) * amount, y: Double(original.height) * amount,
        width: Double(original.width) * (1 - 2 * amount),
        height: Double(original.height) * (1 - 2 * amount))
    save(raster(original.cropping(to: rect)!), "cat_crop\(Int(amount*100))")
}
for (name, gain, offset) in [
    ("cat_darker", 0.7, 0.0), ("cat_brighter", 1.15, 12.0), ("cat_lowcontrast", 0.65, 40.0),
] {
    var data = base
    for i in 0..<data.count where i % 4 != 3 {
        data[i] = UInt8(min(255, max(0, Double(data[i]) * gain + offset)))
    }
    save(data, name)
}
for kind in ["black", "gradient", "noise", "checkerboard"] {
    var data = base
    var random: UInt64 = 1703
    for y in 0..<size {
        for x in 0..<size {
            for c in 0..<3 {
                random = random &* 6_364_136_223_846_793_005 &+ 1
                let value: UInt8 =
                    kind == "black"
                    ? 0
                    : kind == "gradient"
                        ? UInt8(x)
                        : kind == "checkerboard"
                            ? UInt8(((x / 16 + y / 16) % 2) * 255) : UInt8((random >> 32) & 255)
                data[(y * size + x) * 4 + c] = value
            }
        }
    }
    save(data, "control_" + kind)
}
