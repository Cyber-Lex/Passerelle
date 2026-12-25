// Dessine Resources/AppIcon.icns : un terminal et sa passerelle aux quatre couleurs. Dessin original. Usage : swift scripts/icon.swift
import AppKit
let set = NSTemporaryDirectory() + "AppIcon.iconset"
try FileManager.default.createDirectory(atPath: set, withIntermediateDirectories: true)
func rgb(_ v: Int) -> NSColor { NSColor(srgbRed: CGFloat(v >> 16 & 255) / 255, green: CGFloat(v >> 8 & 255) / 255, blue: CGFloat(v & 255) / 255, alpha: 1) }
for (points, scale) in [16, 32, 128, 256, 512].flatMap({ [($0, 1), ($0, 2)] }) {
    let n = points * scale, k = CGFloat(n) / 1024
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: n, pixelsHigh: n, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    NSAffineTransform(transform: AffineTransform(scale: k)).concat()
    let plate = NSBezierPath(roundedRect: NSRect(x: 100, y: 100, width: 824, height: 824), xRadius: 185, yRadius: 185)
    NSGradient(starting: rgb(0x3A4254), ending: rgb(0x0D1018))!.draw(in: plate, angle: -90)
    NSGraphicsContext.saveGraphicsState(); plate.addClip()
    NSGradient(starting: NSColor.white.withAlphaComponent(0.16), ending: .clear)!.draw(in: NSRect(x: 100, y: 640, width: 824, height: 284), angle: -90)
    NSGraphicsContext.restoreGraphicsState()
    NSColor.white.withAlphaComponent(0.18).setStroke(); let edge = NSBezierPath(roundedRect: NSRect(x: 104, y: 104, width: 816, height: 816), xRadius: 181, yRadius: 181); edge.lineWidth = 8; edge.stroke()
    func line(_ width: CGFloat, _ color: NSColor, _ points: [(CGFloat, CGFloat)]) {
        let p = NSBezierPath(); p.lineWidth = width; p.lineCapStyle = .round; p.lineJoinStyle = .round; color.setStroke()
        p.move(to: NSPoint(x: points[0].0, y: points[0].1)); points.dropFirst().forEach { p.line(to: NSPoint(x: $0.0, y: $0.1)) }; p.stroke()
    }
    // Invite de commande.
    line(58, .white, [(238, 800), (338, 716), (238, 632)]); line(58, .white, [(410, 632), (540, 632)])
    // Arche en quatre voussoirs, puis tablier.
    let c = NSPoint(x: 512, y: 270)
    for (i, color) in [0xF0483E, 0xFFB52E, 0x35C26A, 0x3D8BFF].enumerated() {
        let a = 180 - CGFloat(i) * 45, p = NSBezierPath()
        p.appendArc(withCenter: c, radius: 292, startAngle: a - 2.2, endAngle: a - 42.8, clockwise: true); p.appendArc(withCenter: c, radius: 176, startAngle: a - 41.4, endAngle: a - 3.6, clockwise: false); p.close()
        NSGradient(starting: rgb(color).blended(withFraction: 0.25, of: .white)!, ending: rgb(color).blended(withFraction: 0.1, of: .black)!)!.draw(in: p, angle: -90)
    }
    line(50, .white, [(212, 232), (812, 232)])
    try rep.representation(using: .png, properties: [:])!.write(to: URL(filePath: "\(set)/icon_\(points)x\(points)\(scale == 2 ? "@2x" : "").png"))
}
let p = Process(); p.executableURL = URL(filePath: "/usr/bin/iconutil"); p.arguments = ["-c", "icns", set, "-o", "Resources/AppIcon.icns"]
try p.run(); p.waitUntilExit(); try? FileManager.default.removeItem(atPath: set); exit(p.terminationStatus)
