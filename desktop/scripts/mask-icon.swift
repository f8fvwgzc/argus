// Usage: swift mask-icon.swift <in.png> <out.png>
//
// qlmanage renders assets/icon.svg on an opaque white page. This keeps only the icon's rounded
// square (x/y 100...924, corner radius 186 on the 1024 grid, inset by 1 px so no white fringe
// survives) and makes everything around it transparent.
import AppKit

let args = CommandLine.arguments
guard args.count == 3, let source = NSImage(contentsOfFile: args[1]),
      let cgSource = source.cgImage(forProposedRect: nil, context: nil, hints: nil) else {
    FileHandle.standardError.write("usage: swift mask-icon.swift <in.png> <out.png>\n".data(using: .utf8)!)
    exit(2)
}
let side = 1024
let scale = CGFloat(side) / 1024
guard let context = CGContext(
    data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
) else { exit(1) }
let body = CGRect(x: 101 * scale, y: 101 * scale, width: 822 * scale, height: 822 * scale)
context.addPath(CGPath(roundedRect: body, cornerWidth: 185 * scale, cornerHeight: 185 * scale, transform: nil))
context.clip()
context.draw(cgSource, in: CGRect(x: 0, y: 0, width: side, height: side))
guard let masked = context.makeImage(),
      let png = NSBitmapImageRep(cgImage: masked).representation(using: .png, properties: [:]) else { exit(1) }
try png.write(to: URL(fileURLWithPath: args[2]))
