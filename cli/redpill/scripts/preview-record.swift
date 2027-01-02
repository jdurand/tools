import AppKit
import CoreGraphics
import CoreText
import Darwin
import Foundation

struct RGB: Hashable {
    let r: UInt8
    let g: UInt8
    let b: UInt8

    static func fromHex(_ hex: String) -> RGB {
        let h = hex.trimmingCharacters(in: CharacterSet(charactersIn: "#"))
        guard h.count == 6, let v = UInt32(h, radix: 16) else {
            return RGB(r: 13, g: 13, b: 21)
        }
        return RGB(r: UInt8((v >> 16) & 0xff), g: UInt8((v >> 8) & 0xff), b: UInt8(v & 0xff))
    }

    var osc11Reply: String {
        String(format: "\u{1B}]11;rgb:%02x%02x/%02x%02x/%02x%02x\u{1B}\\", r, r, g, g, b, b)
    }
}

struct Cell {
    var ch: Character = " "
    var fg: RGB = RGB(r: 217, g: 230, b: 242)
    var bold: Bool = false
    var dim: Bool = false
}

struct GlyphKey: Hashable {
    let ch: Character
    let fg: RGB
    let bold: Bool
    let dim: Bool
}

struct ClipSpec: Decodable {
    let name: String
    let title: String
    let args: [String]
    let duration: Double
    let bg: String?
    let screenshot_at: Double?
}

final class AnsiTerminal {
    let cols: Int
    let rows: Int
    let bg: RGB
    let replyFd: Int32
    var grid: [Cell]
    var curX: Int = 0
    var curY: Int = 0
    var curFg: RGB = RGB(r: 217, g: 230, b: 242)
    var curBold: Bool = false
    var curDim: Bool = false

    private enum ParseState {
        case normal
        case esc
        case csi(String)
        case osc(String, Bool)
    }
    private var state: ParseState = .normal
    private var utf8Buf: [UInt8] = []

    init(cols: Int, rows: Int, bg: RGB, replyFd: Int32) {
        self.cols = cols
        self.rows = rows
        self.bg = bg
        self.replyFd = replyFd
        self.grid = Array(repeating: Cell(), count: cols * rows)
    }

    func clear() {
        for i in 0..<grid.count {
            grid[i] = Cell()
        }
        curX = 0
        curY = 0
    }

    private func sendReply(_ s: String) {
        let bytes = Array(s.utf8)
        bytes.withUnsafeBytes { ptr in
            if let base = ptr.baseAddress {
                _ = write(replyFd, base, bytes.count)
            }
        }
    }

    func feed(_ data: Data) {
        utf8Buf.append(contentsOf: data)
        var idx = 0
        while idx < utf8Buf.count {
            let b = utf8Buf[idx]
            switch state {
            case .normal:
                if b == 0x1B {
                    state = .esc
                    idx += 1
                } else if b == 0x0D {
                    curX = 0
                    idx += 1
                } else if b == 0x0A {
                    curY = min(rows - 1, curY + 1)
                    idx += 1
                } else if b < 0x20 {
                    idx += 1
                } else if b < 0x80 {
                    putChar(Character(UnicodeScalar(b)))
                    idx += 1
                } else {
                    let needed: Int
                    if (b & 0xE0) == 0xC0 { needed = 2 }
                    else if (b & 0xF0) == 0xE0 { needed = 3 }
                    else if (b & 0xF8) == 0xF0 { needed = 4 }
                    else { idx += 1; continue }
                    if idx + needed > utf8Buf.count {
                        utf8Buf.removeFirst(idx)
                        return
                    }
                    let slice = utf8Buf[idx..<(idx + needed)]
                    if let s = String(bytes: slice, encoding: .utf8), let ch = s.first {
                        putChar(ch)
                    }
                    idx += needed
                }
            case .esc:
                if b == 0x5B {
                    state = .csi("")
                } else if b == 0x5D {
                    state = .osc("", false)
                } else {
                    state = .normal
                }
                idx += 1
            case .osc(var payload, let sawEsc):
                if b == 0x07 {
                    handleOSC(payload)
                    state = .normal
                } else if sawEsc && b == 0x5C {
                    handleOSC(payload)
                    state = .normal
                } else if b == 0x1B {
                    state = .osc(payload, true)
                } else {
                    payload.append(Character(UnicodeScalar(b)))
                    state = .osc(payload, false)
                }
                idx += 1
            case .csi(var seq):
                if b >= 0x40 && b <= 0x7E {
                    handleCSI(params: seq, final: Character(UnicodeScalar(b)))
                    state = .normal
                } else {
                    seq.append(Character(UnicodeScalar(b)))
                    state = .csi(seq)
                }
                idx += 1
            }
        }
        if idx > 0 {
            utf8Buf.removeFirst(idx)
        }
    }

    private func handleOSC(_ payload: String) {
        if payload == "11;?" {
            sendReply(bg.osc11Reply)
        }
    }

    private func putChar(_ ch: Character) {
        if curY >= 0 && curY < rows && curX >= 0 && curX < cols {
            grid[curY * cols + curX] = Cell(ch: ch, fg: curFg, bold: curBold, dim: curDim)
        }
        curX += 1
    }

    private func handleCSI(params: String, final: Character) {
        if final == "c" && (params.isEmpty || params == "0") {
            sendReply("\u{1B}[?62;22c")
            return
        }
        if params.hasPrefix("?") {
            return
        }
        let parts = params.isEmpty ? [] : params.split(separator: ";", omittingEmptySubsequences: false).map { Int($0) ?? 0 }
        switch final {
        case "H", "f":
            let r = (parts.count >= 1 && parts[0] > 0) ? parts[0] - 1 : 0
            let c = (parts.count >= 2 && parts[1] > 0) ? parts[1] - 1 : 0
            curY = max(0, min(rows - 1, r))
            curX = max(0, min(cols - 1, c))
        case "J":
            let mode = parts.first ?? 0
            if mode == 2 || mode == 3 {
                clear()
            }
        case "K":
            for x in curX..<cols {
                grid[curY * cols + x] = Cell()
            }
        case "m":
            if parts.isEmpty {
                resetStyle()
                return
            }
            var i = 0
            while i < parts.count {
                let code = parts[i]
                switch code {
                case 0: resetStyle()
                case 1: curBold = true
                case 2: curDim = true
                case 22:
                    curBold = false
                    curDim = false
                case 30: curFg = RGB(r: 26, g: 26, b: 40)
                case 31: curFg = RGB(r: 255, g: 83, b: 112)
                case 32: curFg = RGB(r: 61, g: 220, b: 151)
                case 33: curFg = RGB(r: 255, g: 209, b: 102)
                case 34: curFg = RGB(r: 79, g: 156, b: 255)
                case 35: curFg = RGB(r: 199, g: 116, b: 255)
                case 36: curFg = RGB(r: 47, g: 214, b: 224)
                case 37: curFg = RGB(r: 216, g: 220, b: 240)
                case 39: curFg = RGB(r: 216, g: 220, b: 240)
                case 90: curFg = RGB(r: 92, g: 94, b: 120)
                case 91: curFg = RGB(r: 255, g: 122, b: 146)
                case 92: curFg = RGB(r: 108, g: 238, b: 180)
                case 93: curFg = RGB(r: 255, g: 224, b: 138)
                case 94: curFg = RGB(r: 124, g: 182, b: 255)
                case 95: curFg = RGB(r: 218, g: 155, b: 255)
                case 96: curFg = RGB(r: 99, g: 230, b: 238)
                case 97: curFg = RGB(r: 240, g: 242, b: 255)
                case 38:
                    if i + 2 < parts.count && parts[i + 1] == 5 {
                        curFg = xterm256(parts[i + 2])
                        i += 2
                    } else if i + 4 < parts.count && parts[i + 1] == 2 {
                        curFg = RGB(r: UInt8(clamping: parts[i + 2]), g: UInt8(clamping: parts[i + 3]), b: UInt8(clamping: parts[i + 4]))
                        i += 4
                    }
                default:
                    break
                }
                i += 1
            }
        default:
            break
        }
    }

    private func resetStyle() {
        curBold = false
        curDim = false
        curFg = RGB(r: 216, g: 220, b: 240)
    }

    private func xterm256(_ n: Int) -> RGB {
        switch n {
        case 0: return RGB(r: 26, g: 26, b: 40)
        case 1, 9: return RGB(r: 255, g: 83, b: 112)
        case 2, 10: return RGB(r: 61, g: 220, b: 151)
        case 3, 11: return RGB(r: 255, g: 209, b: 102)
        case 4, 12: return RGB(r: 79, g: 156, b: 255)
        case 5, 13: return RGB(r: 199, g: 116, b: 255)
        case 6, 14: return RGB(r: 47, g: 214, b: 224)
        case 7, 15: return RGB(r: 240, g: 242, b: 255)
        default: return RGB(r: 61, g: 220, b: 151)
        }
    }
}

final class FrameRenderer {
    let width: Int
    let height: Int
    let cols: Int
    let rows: Int
    let padX: CGFloat = 24
    let padTop: CGFloat = 54
    let padBottom: CGFloat = 18
    let cellW: CGFloat = 12.5
    let cellH: CGFloat = 24.0

    let regularFont: CTFont
    let boldFont: CTFont
    let titleFont: CTFont
    let colorSpace = CGColorSpaceCreateDeviceRGB()
    var buffer: [UInt8]
    var ctx: CGContext
    var glyphCache: [GlyphKey: CTLine] = [:]

    init(cols: Int, rows: Int) {
        self.cols = cols
        self.rows = rows
        self.width = Int((CGFloat(cols) * cellW + padX * 2).rounded(.up) / 2) * 2
        self.height = Int((CGFloat(rows) * cellH + padTop + padBottom).rounded(.up) / 2) * 2

        let regNS = NSFont(name: "Menlo-Regular", size: 19) ?? NSFont.monospacedSystemFont(ofSize: 19, weight: .regular)
        let boldNS = NSFont(name: "Menlo-Bold", size: 19) ?? NSFont.monospacedSystemFont(ofSize: 19, weight: .bold)
        let titleNS = NSFont(name: "SFMono-Medium", size: 13) ?? NSFont.monospacedSystemFont(ofSize: 13, weight: .medium)
        self.regularFont = regNS as CTFont
        self.boldFont = boldNS as CTFont
        self.titleFont = titleNS as CTFont

        self.buffer = Array(repeating: 0, count: width * height * 4)
        self.ctx = CGContext(
            data: &self.buffer,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: CGBitmapInfo.byteOrder32Little.rawValue | CGImageAlphaInfo.premultipliedFirst.rawValue
        )!
        self.ctx.setAllowsAntialiasing(true)
        self.ctx.setShouldSmoothFonts(true)
    }

    private func cachedLine(for key: GlyphKey) -> CTLine {
        if let existing = glyphCache[key] {
            return existing
        }
        let font = key.bold ? boldFont : regularFont
        let alpha: CGFloat = key.dim ? 0.45 : 1.0
        let color = NSColor(
            srgbRed: CGFloat(key.fg.r) / 255.0,
            green: CGFloat(key.fg.g) / 255.0,
            blue: CGFloat(key.fg.b) / 255.0,
            alpha: alpha
        )
        let attr: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: color,
        ]
        let line = CTLineCreateWithAttributedString(NSAttributedString(string: String(key.ch), attributes: attr))
        glyphCache[key] = line
        return line
    }

    func render(term: AnsiTerminal, title: String, bg: RGB) -> Data {
        let w = CGFloat(width)
        let h = CGFloat(height)
        let lightBg = (0.299 * Double(bg.r) + 0.587 * Double(bg.g) + 0.114 * Double(bg.b)) > 128.0

        ctx.setFillColor(red: CGFloat(bg.r) / 255.0, green: CGFloat(bg.g) / 255.0, blue: CGFloat(bg.b) / 255.0, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))

        if lightBg {
            ctx.setFillColor(red: 0.90, green: 0.90, blue: 0.93, alpha: 1.0)
        } else {
            ctx.setFillColor(red: 0.08, green: 0.085, blue: 0.125, alpha: 1.0)
        }
        ctx.fill(CGRect(x: 0, y: h - 36, width: w, height: 36))
        ctx.setFillColor(red: lightBg ? 0.78 : 0.16, green: lightBg ? 0.78 : 0.17, blue: lightBg ? 0.82 : 0.24, alpha: 1.0)
        ctx.fill(CGRect(x: 0, y: h - 37, width: w, height: 1))

        let dots: [(CGFloat, CGFloat, CGFloat, CGFloat)] = [
            (20, 0.99, 0.37, 0.34),
            (38, 0.99, 0.74, 0.20),
            (56, 0.18, 0.80, 0.30),
        ]
        for (dx, r, g, b) in dots {
            ctx.setFillColor(red: r, green: g, blue: b, alpha: 1.0)
            ctx.fillEllipse(in: CGRect(x: dx - 5.5, y: h - 23.5, width: 11, height: 11))
        }

        let titleColor = lightBg
            ? NSColor(srgbRed: 0.20, green: 0.22, blue: 0.28, alpha: 1.0)
            : NSColor(srgbRed: 0.78, green: 0.82, blue: 0.92, alpha: 1.0)
        let titleAttr: [NSAttributedString.Key: Any] = [
            .font: titleFont,
            .foregroundColor: titleColor,
        ]
        let titleLine = CTLineCreateWithAttributedString(NSAttributedString(string: title, attributes: titleAttr))
        let titleBounds = CTLineGetBoundsWithOptions(titleLine, [])
        ctx.textPosition = CGPoint(x: (w - titleBounds.width) / 2.0, y: h - 23)
        CTLineDraw(titleLine, ctx)

        for row in 0..<rows {
            let yTop = h - padTop - CGFloat(row) * cellH - 16
            let rowOffset = row * cols
            for col in 0..<cols {
                let cell = term.grid[rowOffset + col]
                if cell.ch == " " { continue }
                let x = padX + CGFloat(col) * cellW
                let line = cachedLine(for: GlyphKey(ch: cell.ch, fg: cell.fg, bold: cell.bold, dim: cell.dim))
                ctx.textPosition = CGPoint(x: x, y: yTop)
                CTLineDraw(line, ctx)
            }
        }

        return Data(buffer)
    }

    func savePNG(to path: String) {
        guard let cgImage = ctx.makeImage() else { return }
        let rep = NSBitmapImageRep(cgImage: cgImage)
        if let png = rep.representation(using: .png, properties: [:]) {
            try? png.write(to: URL(fileURLWithPath: path))
        }
    }
}

func runClip(
    bin: String,
    spec: ClipSpec,
    cols: Int,
    rows: Int,
    fps: Int,
    renderer: FrameRenderer,
    ffmpegInput: FileHandle?,
    screenshotDir: String
) {
    let bg = RGB.fromHex(spec.bg ?? "#0d0d15")
    var ws = winsize(ws_row: UInt16(rows), ws_col: UInt16(cols), ws_xpixel: 0, ws_ypixel: 0)
    var masterFd: Int32 = 0
    var slaveFd: Int32 = 0
    precondition(openpty(&masterFd, &slaveFd, nil, nil, &ws) == 0, "openpty failed")
    _ = ioctl(slaveFd, TIOCSWINSZ, &ws)
    _ = ioctl(masterFd, TIOCSWINSZ, &ws)

    let slaveHandle = FileHandle(fileDescriptor: slaveFd, closeOnDealloc: false)
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: bin)
    proc.arguments = spec.args
    var env = ProcessInfo.processInfo.environment
    env.removeValue(forKey: "LINES")
    env.removeValue(forKey: "COLUMNS")
    env["TERM"] = "xterm-256color"
    env["COLORTERM"] = "truecolor"
    env["TERM_PROGRAM"] = "rex"
    env["REDPILL_NO_UPDATE_CHECK"] = "1"
    proc.environment = env
    proc.standardInput = slaveHandle
    proc.standardOutput = slaveHandle
    proc.standardError = slaveHandle
    try! proc.run()
    close(slaveFd)

    let flags = fcntl(masterFd, F_GETFL, 0)
    _ = fcntl(masterFd, F_SETFL, flags | O_NONBLOCK)

    let term = AnsiTerminal(cols: cols, rows: rows, bg: bg, replyFd: masterFd)
    let totalFrames = max(1, Int(spec.duration * Double(fps)))
    let rawShotFrame = Int((spec.screenshot_at ?? (spec.duration * 0.72)) * Double(fps))
    let shotFrame = min(max(0, rawShotFrame), totalFrames - 1)
    let frameInterval = 1.0 / Double(fps)
    let startTime = Date()
    var readBuf = [UInt8](repeating: 0, count: 65536)

    for frameIdx in 0..<totalFrames {
        let targetTime = startTime.addingTimeInterval(Double(frameIdx) * frameInterval)
        while Date() < targetTime {
            while true {
                let n = read(masterFd, &readBuf, readBuf.count)
                if n > 0 {
                    term.feed(Data(readBuf[0..<n]))
                } else {
                    break
                }
            }
            usleep(1_500)
        }
        while true {
            let n = read(masterFd, &readBuf, readBuf.count)
            if n > 0 {
                term.feed(Data(readBuf[0..<n]))
            } else {
                break
            }
        }
        if ffmpegInput != nil || frameIdx == shotFrame {
            let raw = renderer.render(term: term, title: spec.title, bg: bg)
            ffmpegInput?.write(raw)
            if frameIdx == shotFrame {
                renderer.savePNG(to: "\(screenshotDir)/\(spec.name).png")
            }
        }
    }

    var q: UInt8 = 0x71
    _ = write(masterFd, &q, 1)
    close(masterFd)
    if proc.isRunning {
        proc.terminate()
    }
    let deadline = Date().addingTimeInterval(1.5)
    while proc.isRunning && Date() < deadline {
        usleep(20_000)
    }
    if proc.isRunning {
        kill(proc.processIdentifier, SIGKILL)
    }
    proc.waitUntilExit()
}

func findExecutable(_ name: String) -> String? {
    let paths = (ProcessInfo.processInfo.environment["PATH"] ?? "/opt/homebrew/bin:/usr/local/bin:/usr/bin")
        .split(separator: ":")
    for dir in paths {
        let full = "\(dir)/\(name)"
        if FileManager.default.isExecutableFile(atPath: full) {
            return full
        }
    }
    return nil
}

guard CommandLine.arguments.count >= 5 else {
    fputs("Usage: preview-record <bin> <out.mp4|-> <screenshot-dir> <clips.json>\n", stderr)
    exit(2)
}

let binPath = CommandLine.arguments[1]
let outPath = CommandLine.arguments[2]
let screenshotDir = CommandLine.arguments[3]
let specPath = CommandLine.arguments[4]

try FileManager.default.createDirectory(atPath: screenshotDir, withIntermediateDirectories: true)
let specData = try Data(contentsOf: URL(fileURLWithPath: specPath))
let clips = try JSONDecoder().decode([ClipSpec].self, from: specData)

let cols = 80
let rows = 24
let fps = 25

let renderer = FrameRenderer(cols: cols, rows: rows)

var ffmpegProc: Process? = nil
var ffmpegInput: FileHandle? = nil
if outPath != "-" {
    if let ffmpegBin = findExecutable("ffmpeg") {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: ffmpegBin)
        proc.arguments = [
            "-y",
            "-f", "rawvideo",
            "-vcodec", "rawvideo",
            "-pix_fmt", "bgra",
            "-s", "\(renderer.width)x\(renderer.height)",
            "-r", "\(fps)",
            "-i", "-",
            "-c:v", "libx264",
            "-pix_fmt", "yuv420p",
            "-crf", "18",
            "-preset", "fast",
            "-movflags", "+faststart",
            outPath,
        ]
        let pipe = Pipe()
        proc.standardInput = pipe
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        try proc.run()
        ffmpegProc = proc
        ffmpegInput = pipe.fileHandleForWriting
    } else {
        fputs("note: ffmpeg not found on PATH; capturing PNG screenshots only\n", stderr)
    }
}

print("Recording \(clips.count) clips @ \(renderer.width)x\(renderer.height) \(fps)fps -> \(outPath)")
fflush(stdout)

for spec in clips {
    print("  clip: \(spec.name) — \(spec.title)")
    fflush(stdout)
    runClip(
        bin: binPath,
        spec: spec,
        cols: cols,
        rows: rows,
        fps: fps,
        renderer: renderer,
        ffmpegInput: ffmpegInput,
        screenshotDir: screenshotDir
    )
}

ffmpegInput?.closeFile()
if let proc = ffmpegProc {
    proc.waitUntilExit()
    if proc.terminationStatus != 0 {
        fputs("ffmpeg exited with \(proc.terminationStatus)\n", stderr)
        exit(1)
    }
}
print("Done: \(screenshotDir)")
fflush(stdout)
