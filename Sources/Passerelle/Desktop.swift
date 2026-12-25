import AppKit
import PasserelleCore
import SwiftUI

/// Un bureau distant affiché dans un onglet, RDP ou VNC.
@MainActor @Observable class DesktopController {
    enum State: Equatable { case connecting, connected, reconnecting, ended(String?) }
    var state = State.connecting
    var isEnded: Bool { if case .ended = state { true } else { false } }
    /// Vrai si la session a pris fin parce que les identifiants ont été refusés.
    @ObservationIgnored var refused = false
    let session: Session
    @ObservationIgnored let view: DesktopView
    @ObservationIgnored var onEnd: () -> Void = {}
    @ObservationIgnored private var clipboardCount = -1

    init(_ session: Session, _ view: DesktopView) { self.session = session; self.view = view; view.controller = self }
    func start(password: String?, through localPort: Int?) throws {}
    func stop() {}
    func pushClipboard() {}
    func sendCtrlAltDel() {}

    /// Vrai si le presse-papiers du Mac a changé depuis le dernier échange.
    func clipboardChanged() -> Bool {
        let n = NSPasteboard.general.changeCount
        guard session.clipboard, n != clipboardCount else { return false }
        clipboardCount = n; return true
    }
    func received(clipboard s: String) {
        guard session.clipboard else { return }
        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(s, forType: .string)
        clipboardCount = NSPasteboard.general.changeCount
    }
}

/// Pose une question depuis le fil réseau. Passe par la boucle d'événements et non par la file principale,
/// qui resterait bloquée (donc tous les terminaux aussi) pendant que la boîte est ouverte.
func ask<T: Sendable>(_ question: @escaping @MainActor @Sendable () -> T) -> T {
    let done = DispatchSemaphore(value: 0)
    nonisolated(unsafe) var answer: T?
    RunLoop.main.perform(inModes: [.common]) { answer = MainActor.assumeIsolated(question); done.signal() }
    CFRunLoopWakeUp(CFRunLoopGetMain())
    done.wait()
    return answer!
}

/// Regroupe les rafales d'images : un seul dessin en attente à la fois.
final class Pending: @unchecked Sendable {
    private let lock = NSLock(); private var on = false
    func raise() -> Bool { lock.withLock { if on { return false }; on = true; return true } }
    func lower() { lock.withLock { on = false } }
}

class DesktopView: NSView, @preconcurrency NSTextInputClient {
    enum MouseAction { case move, button(Int, Bool), wheel(CGFloat, CGFloat) }
    enum Modifier: CaseIterable { case shift, control, alt, altGr }

    weak var controller: DesktopController?
    private var remote = NSSize(width: 1, height: 1)
    private var cursor = NSCursor.arrow
    private(set) var held = Set<Modifier>()        // touches de modification enfoncées à distance
    private var pressed: [UInt16: String] = [:]   // autres touches enfoncées à distance
    private var marked = ""

    // À fournir par chaque protocole.
    var isLive: Bool { false }
    var acceptsText: Bool { true }
    func frameImage() -> (data: Data, width: Int, height: Int, stride: Int)? { nil }
    func mouse(_ e: NSEvent, _ action: MouseAction) {}
    func send(modifier: Modifier, _ down: Bool) {}
    func send(key code: UInt16, _ characters: String, _ down: Bool, isRepeat: Bool) {}
    func send(text: String) {}

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layerContentsRedrawPolicy = .onSetNeedsDisplay
        layer?.contentsGravity = .resizeAspect
        layer?.backgroundColor = NSColor.black.cgColor
        setAccessibilityLabel("Bureau distant")
    }
    required init?(coder: NSCoder) { nil }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override var wantsUpdateLayer: Bool { true }

    override func updateLayer() {
        guard let f = frameImage(), f.width > 0, f.height > 0 else { return }
        remote = NSSize(width: f.width, height: f.height)
        layer?.contents = CGImage(width: f.width, height: f.height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: f.stride,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: [.byteOrder32Little, CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipFirst.rawValue)],
                                  provider: CGDataProvider(data: f.data as CFData)!, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
    }

    // MARK: souris

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        trackingAreas.forEach(removeTrackingArea)
        addTrackingArea(NSTrackingArea(rect: .zero, options: [.mouseMoved, .activeInKeyWindow, .inVisibleRect, .cursorUpdate], owner: self))
    }
    override func resetCursorRects() { addCursorRect(bounds, cursor: cursor) }
    /// Sans image : flèche si `w` vaut 0, pointeur masqué sinon.
    func setCursor(_ bgra: Data?, _ w: Int, _ h: Int, _ hot: NSPoint) {
        if let bgra, w > 0, h > 0, let provider = CGDataProvider(data: bgra as CFData),
           let image = CGImage(width: w, height: h, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: w * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                               bitmapInfo: [.byteOrder32Little, CGBitmapInfo(rawValue: CGImageAlphaInfo.first.rawValue)], provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent) {
            let k = scale
            cursor = NSCursor(image: NSImage(cgImage: image, size: NSSize(width: CGFloat(w) * k, height: CGFloat(h) * k)), hotSpot: NSPoint(x: hot.x * k, y: hot.y * k))
        } else { cursor = w == 1 ? NSCursor(image: NSImage(size: NSSize(width: 1, height: 1)), hotSpot: .zero) : .arrow }
        window?.invalidateCursorRects(for: self)
    }
    /// Points locaux par pixel distant.
    private var scale: CGFloat { min(bounds.width / remote.width, bounds.height / remote.height) }
    /// Pixel distant sous la souris.
    func position(_ e: NSEvent) -> (x: Int, y: Int)? {
        let k = scale
        guard k > 0 else { return nil }
        let p = convert(e.locationInWindow, from: nil)
        let x = (p.x - (bounds.width - remote.width * k) / 2) / k, y = (p.y - (bounds.height - remote.height * k) / 2) / k
        return (Int(min(max(x, 0), remote.width - 1)), Int(min(max(y, 0), remote.height - 1)))
    }
    private func press(_ e: NSEvent, _ n: Int) { window?.makeFirstResponder(self); controller?.pushClipboard(); mouse(e, .button(n, true)) }
    override func mouseMoved(with e: NSEvent) { mouse(e, .move) }
    override func mouseDragged(with e: NSEvent) { mouse(e, .move) }
    override func rightMouseDragged(with e: NSEvent) { mouse(e, .move) }
    override func otherMouseDragged(with e: NSEvent) { mouse(e, .move) }
    override func mouseDown(with e: NSEvent) { press(e, 0) }
    override func mouseUp(with e: NSEvent) { mouse(e, .button(0, false)) }
    override func rightMouseDown(with e: NSEvent) { press(e, 1) }
    override func rightMouseUp(with e: NSEvent) { mouse(e, .button(1, false)) }
    override func otherMouseDown(with e: NSEvent) { press(e, e.buttonNumber) }
    override func otherMouseUp(with e: NSEvent) { mouse(e, .button(e.buttonNumber, false)) }
    override func scrollWheel(with e: NSEvent) { mouse(e, .wheel(e.scrollingDeltaX, e.scrollingDeltaY)) }

    // MARK: clavier
    // Le texte part en caractères, donc | { } [ ] @ et les accents d'un clavier Mac arrivent justes.
    // Les raccourcis et les touches de fonction partent en touches.

    static let special: Set<UInt16> = [36, 48, 49, 51, 53, 76, 117, 115, 119, 116, 121, 123, 124, 125, 126,
                                       122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 114]
    private func set(_ m: Modifier, _ down: Bool) {
        guard isLive, held.contains(m) != down else { return }
        if down { held.insert(m) } else { held.remove(m) }
        send(modifier: m, down)
    }
    private func releaseKeys() {
        held.forEach { set($0, false) }
        pressed.forEach { send(key: $0, $1, false, isRepeat: false) }
        pressed = [:]
    }
    override func flagsChanged(with e: NSEvent) {
        set(.shift, e.modifierFlags.contains(.shift)); set(.control, e.modifierFlags.contains(.control))
        if !e.modifierFlags.contains(.option) { set(.alt, false); set(.altGr, false) }
    }
    override func keyDown(with e: NSEvent) {
        guard isLive else { return }
        let special = Self.special.contains(e.keyCode) && marked.isEmpty
        if special || !acceptsText || e.modifierFlags.contains(.control) {
            // Alt+Tab, Alt+F4… ; sans envoi de texte, Option + lettre joue le rôle d'AltGr.
            if e.modifierFlags.contains(.option) { set(special || acceptsText ? .alt : .altGr, true) }
            let c = pressed[e.keyCode] ?? e.charactersIgnoringModifiers ?? ""
            pressed[e.keyCode] = c
            send(key: e.keyCode, c, true, isRepeat: e.isARepeat)
        } else { interpretKeyEvents([e]) }
    }
    override func keyUp(with e: NSEvent) { if let c = pressed.removeValue(forKey: e.keyCode) { send(key: e.keyCode, c, false, isRepeat: false) } }
    /// ⌘C, ⌘V, ⌘X, ⌘A, ⌘Z… deviennent Ctrl+touche ; ⌘T, ⌘W et ⌘Q restent à Passerelle.
    override func performKeyEquivalent(with e: NSEvent) -> Bool {
        guard isLive, window?.firstResponder === self, e.type == .keyDown,
              e.modifierFlags.intersection([.command, .control, .option]) == .command,
              let c = e.charactersIgnoringModifiers?.lowercased(), !c.isEmpty, "cvxazysfbiu".contains(c) else { return false }
        controller?.pushClipboard()
        send(modifier: .control, true); send(key: e.keyCode, c, true, isRepeat: false)
        send(key: e.keyCode, c, false, isRepeat: false); send(modifier: .control, false)
        return true
    }
    override func becomeFirstResponder() -> Bool { controller?.pushClipboard(); return true }
    override func resignFirstResponder() -> Bool { releaseKeys(); return true }

    func insertText(_ string: Any, replacementRange: NSRange) {
        marked = ""
        if let s = (string as? NSAttributedString)?.string ?? string as? String { send(text: s) }
    }
    override func doCommand(by selector: Selector) {}
    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) { marked = (string as? NSAttributedString)?.string ?? string as? String ?? "" }
    func unmarkText() { marked = "" }
    func selectedRange() -> NSRange { NSRange(location: NSNotFound, length: 0) }
    func markedRange() -> NSRange { marked.isEmpty ? NSRange(location: NSNotFound, length: 0) : NSRange(location: 0, length: marked.utf16.count) }
    func hasMarkedText() -> Bool { !marked.isEmpty }
    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? { nil }
    func validAttributesForMarkedText() -> [NSAttributedString.Key] { [] }
    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect { window?.convertToScreen(convert(bounds, to: nil)) ?? .zero }
    func characterIndex(for point: NSPoint) -> Int { NSNotFound }
}
