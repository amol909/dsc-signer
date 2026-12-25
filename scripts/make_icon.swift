// Draws the app icon. Run: swift scripts/make_icon.swift
// Writes app/icon/icon.icns. Run it again only to change the design.
import AppKit

let space = CGColorSpace(name: CGColorSpace.sRGB)!

func color(_ hex: Int, _ alpha: CGFloat = 1) -> CGColor {
    CGColor(
        colorSpace: space,
        components: [
            CGFloat(hex >> 16 & 255) / 255, CGFloat(hex >> 8 & 255) / 255,
            CGFloat(hex & 255) / 255, alpha,
        ])!
}

func rounded(_ rect: CGRect, _ radius: CGFloat) -> CGPath {
    CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
}

/// The design uses a 1024-point square with its origin at the bottom left.
func draw(_ size: Int) -> Data {
    let context = CGContext(
        data: nil, width: size, height: size, bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.interpolationQuality = .high
    let scale = CGFloat(size) / 1024
    context.scaleBy(x: scale, y: scale)

    let tile = rounded(CGRect(x: 100, y: 100, width: 824, height: 824), 186)
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -10 * scale), blur: 24 * scale, color: color(0, 0.3))
    context.addPath(tile)
    context.setFillColor(color(0x5e6ad2))
    context.fillPath()
    context.restoreGState()

    context.saveGState()
    context.addPath(tile)
    context.clip()
    let gradient = CGGradient(
        colorsSpace: space, colors: [color(0x8a95f7), color(0x5e6ad2), color(0x3d47a3)] as CFArray,
        locations: [0, 0.5, 1])!
    context.drawLinearGradient(
        gradient, start: CGPoint(x: 300, y: 924), end: CGPoint(x: 724, y: 100),
        options: [.drawsBeforeStartLocation, .drawsAfterEndLocation])
    context.restoreGState()

    // The sheet
    context.saveGState()
    context.translateBy(x: 512, y: 512)
    context.rotate(by: -0.06)
    context.translateBy(x: -512, y: -512)
    context.saveGState()
    context.setShadow(offset: CGSize(width: 0, height: -22 * scale), blur: 60 * scale, color: color(0x141a4d, 0.5))
    context.addPath(rounded(CGRect(x: 302, y: 242, width: 420, height: 540), 44))
    context.setFillColor(color(0xffffff))
    context.fillPath()
    context.restoreGState()
    context.setFillColor(color(0xd9dcef))
    for (y, width) in [(686, 170), (626, 300), (566, 260)] {
        context.addPath(rounded(CGRect(x: 362, y: y, width: width, height: 26), 13))
    }
    context.fillPath()

    // The signature
    let line = CGMutablePath()
    line.move(to: CGPoint(x: 366, y: 352))
    line.addCurve(to: CGPoint(x: 456, y: 474), control1: CGPoint(x: 404, y: 428), control2: CGPoint(x: 440, y: 492))
    line.addCurve(to: CGPoint(x: 438, y: 336), control1: CGPoint(x: 474, y: 454), control2: CGPoint(x: 412, y: 344))
    line.addCurve(to: CGPoint(x: 522, y: 420), control1: CGPoint(x: 464, y: 328), control2: CGPoint(x: 496, y: 430))
    line.addCurve(to: CGPoint(x: 526, y: 344), control1: CGPoint(x: 542, y: 412), control2: CGPoint(x: 504, y: 346))
    line.addCurve(to: CGPoint(x: 590, y: 392), control1: CGPoint(x: 552, y: 342), control2: CGPoint(x: 568, y: 394))
    line.addCurve(to: CGPoint(x: 660, y: 372), control1: CGPoint(x: 612, y: 390), control2: CGPoint(x: 604, y: 340))
    context.addPath(line)
    context.setStrokeColor(color(0x5e6ad2))
    context.setLineWidth(27)
    context.setLineCap(.round)
    context.setLineJoin(.round)
    context.strokePath()
    context.restoreGState()

    let bitmap = NSBitmapImageRep(cgImage: context.makeImage()!)
    return bitmap.representation(using: .png, properties: [:])!
}

let set = FileManager.default.temporaryDirectory.appendingPathComponent("dsc-\(UUID().uuidString).iconset")
try FileManager.default.createDirectory(at: set, withIntermediateDirectories: true)
defer { try? FileManager.default.removeItem(at: set) }
for size in [16, 32, 128, 256, 512] {
    try draw(size).write(to: set.appendingPathComponent("icon_\(size)x\(size).png"))
    try draw(size * 2).write(to: set.appendingPathComponent("icon_\(size)x\(size)@2x.png"))
}
let tool = Process()
tool.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
tool.arguments = ["-c", "icns", set.path, "-o", "app/icon/icon.icns"]
try tool.run()
tool.waitUntilExit()
print(tool.terminationStatus == 0 ? "app/icon/icon.icns" : "iconutil failed")
