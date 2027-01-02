import AppKit
import CoreGraphics
import CoreText
import Foundation
import ScreenSaver

private let kModuleName = "com.jdurand.redpill.saver"
private let kDefaultColor = "green"
private let kDefaultFontSize = 22
private let kDefaultSpeed = 7
private let kDefaultDense = true
private let kMinFontSize = 14
private let kMaxFontSize = 36

private let kColorOptions: [(label: String, key: String, code: UInt8)] = [
    ("Green", "green", UInt8(REDPILL_COLOR_GREEN)),
    ("Cyan", "cyan", UInt8(REDPILL_COLOR_CYAN)),
    ("Magenta", "magenta", UInt8(REDPILL_COLOR_MAGENTA)),
    ("Blue", "blue", UInt8(REDPILL_COLOR_BLUE)),
    ("Red", "red", UInt8(REDPILL_COLOR_RED)),
    ("Yellow", "yellow", UInt8(REDPILL_COLOR_YELLOW)),
    ("White", "white", UInt8(REDPILL_COLOR_WHITE)),
    ("Rainbow", "rainbow", UInt8(REDPILL_COLOR_RAINBOW)),
]

private struct SaverSettings {
    var colorKey: String
    var fontSize: Int
    var speed: Int
    var dense: Bool
    var message: String

    static func load() -> SaverSettings {
        let defaults = ScreenSaverDefaults(forModuleWithName: kModuleName)
        defaults?.register(defaults: [
            "color": kDefaultColor,
            "fontSize": kDefaultFontSize,
            "speed": kDefaultSpeed,
            "dense": kDefaultDense,
            "message": "",
        ])
        let rawColor = (defaults?.string(forKey: "color") ?? kDefaultColor).lowercased()
        let colorKey = kColorOptions.contains(where: { $0.key == rawColor }) ? rawColor : kDefaultColor
        let storedFont = defaults?.integer(forKey: "fontSize") ?? kDefaultFontSize
        let fontSize = max(kMinFontSize, min(kMaxFontSize, storedFont == 0 ? kDefaultFontSize : storedFont))
        let storedSpeed = defaults?.object(forKey: "speed") as? Int ?? kDefaultSpeed
        let speed = max(0, min(10, storedSpeed))
        let dense = defaults?.object(forKey: "dense") as? Bool ?? kDefaultDense
        let message = defaults?.string(forKey: "message") ?? ""
        return SaverSettings(
            colorKey: colorKey,
            fontSize: fontSize,
            speed: speed,
            dense: dense,
            message: message
        )
    }

    func save() {
        guard let defaults = ScreenSaverDefaults(forModuleWithName: kModuleName) else { return }
        defaults.set(colorKey, forKey: "color")
        defaults.set(fontSize, forKey: "fontSize")
        defaults.set(speed, forKey: "speed")
        defaults.set(dense, forKey: "dense")
        defaults.set(message, forKey: "message")
        defaults.synchronize()
    }

    var ffiConfig: RedpillConfig {
        let code = kColorOptions.first(where: { $0.key == colorKey })?.code ?? UInt8(REDPILL_COLOR_GREEN)
        return RedpillConfig(
            color: code,
            speed: UInt8(max(0, min(10, speed))),
            dense: dense ? 1 : 0,
            tail_fade: 1,
            depth: 1,
            fractional: 1,
            flash: 1,
            bg_r: 0,
            bg_g: 0,
            bg_b: 0
        )
    }
}

private struct GlyphKey: Hashable {
    let codepoint: UInt32
    let r: UInt8
    let g: UInt8
    let b: UInt8
    let bold: Bool
}

@objc(RedpillSaverView)
public final class RedpillSaverView: ScreenSaverView {
    private var settings = SaverSettings.load()
    private var engine: OpaquePointer?
    private var cols: Int = 0
    private var rows: Int = 0
    private var cellW: CGFloat = 14
    private var cellH: CGFloat = 26
    private var baselineOffset: CGFloat = 6
    private var regularFont: CTFont?
    private var boldFont: CTFont?
    private var activePointSize: CGFloat = 0
    private var glyphCache: [GlyphKey: CTLine] = [:]

    private var configPanel: NSPanel?
    private var colorPopup: NSPopUpButton?
    private var fontSlider: NSSlider?
    private var fontLabel: NSTextField?
    private var speedSlider: NSSlider?
    private var speedLabel: NSTextField?
    private var denseCheckbox: NSButton?
    private var messageField: NSTextField?

    public override init?(frame: NSRect, isPreview: Bool) {
        super.init(frame: frame, isPreview: isPreview)
        commonInit()
    }

    public required init?(coder: NSCoder) {
        super.init(coder: coder)
        commonInit()
    }

    deinit {
        if let eng = engine {
            redpill_engine_free(eng)
            engine = nil
        }
    }

    private func commonInit() {
        wantsLayer = true
        settings = SaverSettings.load()
        rebuildLayoutAndEngine()
    }

    public override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        rebuildLayoutAndEngine()
    }

    private func effectiveFontPointSize() -> CGFloat {
        let base = CGFloat(settings.fontSize)
        if isPreview && bounds.height > 0 && bounds.height < 600 {
            return max(9.0, (base * bounds.height / 720.0).rounded())
        }
        return base
    }

    private func ensureFonts(pointSize: CGFloat) {
        if abs(pointSize - activePointSize) < 0.25, regularFont != nil {
            return
        }
        activePointSize = pointSize
        let reg = NSFont(name: "Menlo-Regular", size: pointSize)
            ?? NSFont.monospacedSystemFont(ofSize: pointSize, weight: .regular)
        let bold = NSFont(name: "Menlo-Bold", size: pointSize)
            ?? NSFont.monospacedSystemFont(ofSize: pointSize, weight: .bold)
        regularFont = reg as CTFont
        boldFont = bold as CTFont

        let sample = CTLineCreateWithAttributedString(
            NSAttributedString(string: "W", attributes: [.font: reg])
        )
        let width = CGFloat(CTLineGetTypographicBounds(sample, nil, nil, nil))
        let ascent = CTFontGetAscent(reg as CTFont)
        let descent = CTFontGetDescent(reg as CTFont)
        let leading = CTFontGetLeading(reg as CTFont)
        cellW = max(6.0, (width * 1.08).rounded(.up))
        cellH = max(10.0, ((ascent + descent + leading) * 1.08).rounded(.up))
        baselineOffset = descent + (cellH - (ascent + descent)) * 0.5
        glyphCache.removeAll(keepingCapacity: true)
    }

    private func rebuildLayoutAndEngine() {
        let w = max(bounds.width, 64)
        let h = max(bounds.height, 64)
        ensureFonts(pointSize: effectiveFontPointSize())

        let newCols = max(1, Int(floor(w / cellW)))
        let newRows = max(1, Int(floor(h / cellH)))
        let cfg = settings.ffiConfig

        if let eng = engine {
            if newCols != cols || newRows != rows {
                cols = newCols
                rows = newRows
                redpill_engine_resize(eng, UInt16(min(cols, Int(UInt16.max))), UInt16(min(rows, Int(UInt16.max))))
            }
            settings.message.withCString { cmsg in
                redpill_engine_configure(eng, cfg, settings.message.isEmpty ? nil : cmsg)
            }
            updateAnimationInterval(eng)
        } else {
            cols = newCols
            rows = newRows
            engine = settings.message.withCString { cmsg in
                redpill_engine_new(
                    UInt16(min(cols, Int(UInt16.max))),
                    UInt16(min(rows, Int(UInt16.max))),
                    cfg,
                    settings.message.isEmpty ? nil : cmsg
                )
            }
            if let eng = engine {
                updateAnimationInterval(eng)
            }
        }
    }

    private func updateAnimationInterval(_ eng: OpaquePointer) {
        let ms = redpill_engine_frame_interval_ms(eng)
        animationTimeInterval = max(0.016, Double(ms) / 1000.0)
    }

    private func cachedLine(for key: GlyphKey) -> CTLine? {
        if let existing = glyphCache[key] {
            return existing
        }
        guard let scalar = UnicodeScalar(key.codepoint),
              let font = key.bold ? boldFont : regularFont else {
            return nil
        }
        if glyphCache.count > 12_000 {
            glyphCache.removeAll(keepingCapacity: true)
        }
        let color = NSColor(
            srgbRed: CGFloat(key.r) / 255.0,
            green: CGFloat(key.g) / 255.0,
            blue: CGFloat(key.b) / 255.0,
            alpha: 1.0
        )
        let attr: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: color,
        ]
        let line = CTLineCreateWithAttributedString(
            NSAttributedString(string: String(scalar), attributes: attr)
        )
        glyphCache[key] = line
        return line
    }

    public override func animateOneFrame() {
        guard let eng = engine else { return }
        redpill_engine_step(eng)
        needsDisplay = true
    }

    public override func draw(_ rect: NSRect) {
        guard let ctx = NSGraphicsContext.current?.cgContext else { return }
        ctx.setFillColor(red: 0, green: 0, blue: 0, alpha: 1)
        ctx.fill(bounds)

        guard let eng = engine, cols > 0, rows > 0 else { return }
        var len: Int = 0
        guard let ptr = redpill_engine_cells(eng, &len), len >= cols * rows else { return }

        ctx.setAllowsAntialiasing(true)
        ctx.setShouldSmoothFonts(true)

        let gridW = CGFloat(cols) * cellW
        let gridH = CGFloat(rows) * cellH
        let originX = floor((bounds.width - gridW) * 0.5)
        let originY = floor((bounds.height - gridH) * 0.5)

        for row in 0..<rows {
            let y = originY + CGFloat(rows - 1 - row) * cellH + baselineOffset
            let rowStart = row * cols
            for col in 0..<cols {
                let cell = ptr[rowStart + col]
                if cell.codepoint == 32 || cell.codepoint == 0 { continue }
                if (cell.flags & UInt8(REDPILL_CELL_CONTINUATION)) != 0 { continue }
                if cell.r == 0 && cell.g == 0 && cell.b == 0 { continue }

                let key = GlyphKey(
                    codepoint: cell.codepoint,
                    r: cell.r,
                    g: cell.g,
                    b: cell.b,
                    bold: (cell.flags & UInt8(REDPILL_CELL_BOLD)) != 0
                )
                guard let line = cachedLine(for: key) else { continue }
                ctx.textPosition = CGPoint(x: originX + CGFloat(col) * cellW, y: y)
                CTLineDraw(line, ctx)
            }
        }
    }

    public override var hasConfigureSheet: Bool {
        true
    }

    public override var configureSheet: NSWindow? {
        if configPanel == nil {
            configPanel = buildConfigurePanel()
        }
        syncControlsFromSettings()
        return configPanel
    }

    private func buildConfigurePanel() -> NSPanel {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 380, height: 252),
            styleMask: [.titled],
            backing: .buffered,
            defer: false
        )
        panel.title = "Redpill Options"
        guard let content = panel.contentView else { return panel }

        func addLabel(_ text: String, x: CGFloat, y: CGFloat, w: CGFloat = 104) -> NSTextField {
            let label = NSTextField(labelWithString: text)
            label.frame = NSRect(x: x, y: y, width: w, height: 20)
            label.alignment = .right
            content.addSubview(label)
            return label
        }

        // Color selector
        _ = addLabel("Color:", x: 16, y: 204)
        let popup = NSPopUpButton(frame: NSRect(x: 128, y: 200, width: 228, height: 26), pullsDown: false)
        for option in kColorOptions {
            popup.addItem(withTitle: option.label)
        }
        content.addSubview(popup)
        colorPopup = popup

        // Font size slider (default 22pt)
        _ = addLabel("Font Size:", x: 16, y: 166)
        let fSlider = NSSlider(
            value: Double(settings.fontSize),
            minValue: Double(kMinFontSize),
            maxValue: Double(kMaxFontSize),
            target: self,
            action: #selector(sliderChanged(_:))
        )
        fSlider.frame = NSRect(x: 128, y: 164, width: 174, height: 22)
        fSlider.isContinuous = true
        content.addSubview(fSlider)
        fontSlider = fSlider

        let fLabel = NSTextField(labelWithString: "\(settings.fontSize) pt")
        fLabel.frame = NSRect(x: 308, y: 165, width: 52, height: 20)
        fLabel.alignment = .left
        content.addSubview(fLabel)
        fontLabel = fLabel

        // Speed slider (0-10)
        _ = addLabel("Speed:", x: 16, y: 130)
        let sSlider = NSSlider(
            value: Double(settings.speed),
            minValue: 0,
            maxValue: 10,
            target: self,
            action: #selector(sliderChanged(_:))
        )
        sSlider.frame = NSRect(x: 128, y: 128, width: 174, height: 22)
        sSlider.numberOfTickMarks = 11
        sSlider.allowsTickMarkValuesOnly = true
        sSlider.isContinuous = true
        content.addSubview(sSlider)
        speedSlider = sSlider

        let sLabel = NSTextField(labelWithString: "\(settings.speed)")
        sLabel.frame = NSRect(x: 308, y: 129, width: 52, height: 20)
        sLabel.alignment = .left
        content.addSubview(sLabel)
        speedLabel = sLabel

        // Dense columns toggle
        let denseBtn = NSButton(checkboxWithTitle: "Dense full-width columns", target: nil, action: nil)
        denseBtn.frame = NSRect(x: 128, y: 94, width: 228, height: 22)
        content.addSubview(denseBtn)
        denseCheckbox = denseBtn

        // Optional centered banner message
        _ = addLabel("Message:", x: 16, y: 58)
        let msgField = NSTextField(frame: NSRect(x: 128, y: 56, width: 228, height: 24))
        msgField.placeholderString = "Optional centered banner"
        content.addSubview(msgField)
        messageField = msgField

        // Version footer + Cancel / OK buttons
        let verStr = redpill_engine_version().map { String(cString: $0) } ?? ""
        let verLabel = NSTextField(labelWithString: "redpill \(verStr)")
        verLabel.frame = NSRect(x: 20, y: 18, width: 150, height: 18)
        verLabel.textColor = .secondaryLabelColor
        verLabel.font = NSFont.systemFont(ofSize: 11)
        content.addSubview(verLabel)

        let cancelBtn = NSButton(title: "Cancel", target: self, action: #selector(cancelOptions(_:)))
        cancelBtn.frame = NSRect(x: 192, y: 14, width: 78, height: 28)
        cancelBtn.keyEquivalent = "\u{1b}"
        content.addSubview(cancelBtn)

        let okBtn = NSButton(title: "OK", target: self, action: #selector(saveOptions(_:)))
        okBtn.frame = NSRect(x: 278, y: 14, width: 78, height: 28)
        okBtn.keyEquivalent = "\r"
        content.addSubview(okBtn)

        return panel
    }

    private func syncControlsFromSettings() {
        settings = SaverSettings.load()
        let idx = kColorOptions.firstIndex(where: { $0.key == settings.colorKey }) ?? 0
        colorPopup?.selectItem(at: idx)
        fontSlider?.integerValue = settings.fontSize
        fontLabel?.stringValue = "\(settings.fontSize) pt"
        speedSlider?.integerValue = settings.speed
        speedLabel?.stringValue = "\(settings.speed)"
        denseCheckbox?.state = settings.dense ? .on : .off
        messageField?.stringValue = settings.message
    }

    @objc private func sliderChanged(_ sender: Any?) {
        if let f = fontSlider {
            fontLabel?.stringValue = "\(f.integerValue) pt"
        }
        if let s = speedSlider {
            speedLabel?.stringValue = "\(s.integerValue)"
        }
    }

    @objc private func cancelOptions(_ sender: Any?) {
        guard let panel = configPanel else { return }
        if let parent = panel.sheetParent {
            parent.endSheet(panel, returnCode: .cancel)
        } else {
            panel.orderOut(nil)
        }
    }

    @objc private func saveOptions(_ sender: Any?) {
        let idx = max(0, min(kColorOptions.count - 1, colorPopup?.indexOfSelectedItem ?? 0))
        settings.colorKey = kColorOptions[idx].key
        settings.fontSize = max(kMinFontSize, min(kMaxFontSize, fontSlider?.integerValue ?? kDefaultFontSize))
        settings.speed = max(0, min(10, speedSlider?.integerValue ?? kDefaultSpeed))
        settings.dense = (denseCheckbox?.state ?? .on) == .on
        settings.message = messageField?.stringValue.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        settings.save()
        rebuildLayoutAndEngine()
        needsDisplay = true

        guard let panel = configPanel else { return }
        if let parent = panel.sheetParent {
            parent.endSheet(panel, returnCode: .OK)
        } else {
            panel.orderOut(nil)
        }
    }
}
