import AppKit
import Foundation

let destination=URL(fileURLWithPath:CommandLine.arguments[1])
try FileManager.default.createDirectory(at:destination,withIntermediateDirectories:true)
let dates=["१४ मई २०२४","१७ जून २०२३","०८ जनवरी २०२२","२१ नवंबर २०२५"]
var manifest:[[String:Any]]=[]
for (index,date) in dates.enumerated() {
    for size in [24,32,40] {
        let name="hindi-date-\(index)-font-\(size).png"
        let lines=["निमंत्रण","अतिथि: मीरा वर्मा","कार्यक्रम: संगीत संध्या","तारीख: \(date)","स्थान: कमल सभागृह","यह निमंत्रण की एक प्रति है।"]
        let bitmap=NSBitmapImageRep(bitmapDataPlanes:nil,pixelsWide:1400,pixelsHigh:900,bitsPerSample:8,samplesPerPixel:4,hasAlpha:true,isPlanar:false,colorSpaceName:.deviceRGB,bytesPerRow:0,bitsPerPixel:0)!
        NSGraphicsContext.saveGraphicsState();NSGraphicsContext.current=NSGraphicsContext(bitmapImageRep:bitmap)
        NSColor.white.setFill();NSRect(x:0,y:0,width:1400,height:900).fill()
        for (i,line) in lines.enumerated() {
            (line as NSString).draw(in:NSRect(x:65,y:780-i*82,width:1270,height:70),withAttributes:[.font:NSFont.systemFont(ofSize:CGFloat(i==0 ? 37:size),weight:i==0 ? .semibold:.regular),.foregroundColor:NSColor.black])
        }
        NSGraphicsContext.restoreGraphicsState()
        try bitmap.representation(using:.png,properties:[:])!.write(to:destination.appendingPathComponent(name))
        manifest.append(["image":name,"date":date,"font_size":size,"original_lines":lines])
    }
}
try JSONSerialization.data(withJSONObject:manifest,options:[.prettyPrinted,.sortedKeys]).write(to:destination.appendingPathComponent("expected.json"))
print("Rendered \(manifest.count) constructed Hindi date variants.")
