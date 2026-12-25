import AppKit
import CRDP
import PasserelleCore
import SwiftUI

/// Une connexion RDP affichée dans un onglet.
@MainActor final class RDPController: DesktopController {
    @ObservationIgnored private var screen: RDPView { view as! RDPView }
    @ObservationIgnored fileprivate var handle: OpaquePointer?
    @ObservationIgnored private let framePending = Pending()

    init(_ session: Session) { super.init(session, RDPView()); screen.controller = self }

    override func start(password: String?, through localPort: Int?) throws {
        let scale = view.window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        let size = view.bounds.width > 200 ? view.bounds.size : NSSize(width: 1280, height: 800)
        var args = try session.rdpArguments(width: Int(size.width * scale), height: Int(size.height * scale), scale: Int(scale * 100), through: localPort)
        if RDPView.french { args.append("/kbd:layout:0x040C") }
        let config = URL.applicationSupportDirectory.appending(path: "Passerelle/rdp")
        try FileManager.default.createDirectory(at: config, withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // Retenu jusqu'au rappel `ended`, toujours émis en dernier.
        let me = Unmanaged.passRetained(self)
        let callbacks = crdp_callbacks(
            user: me.toOpaque(),
            connected: { u in RDPController.main(u) { $0.state = .connected; $0.screen.updateSize(); $0.pushClipboard() } },
            reconnecting: { u in RDPController.main(u) { $0.state = .reconnecting } },
            ended: { u, message, refused in
                let text = message.map { String(cString: $0) }, box = Unmanaged<RDPController>.fromOpaque(u!)
                DispatchQueue.main.async { let c = box.takeRetainedValue(); c.refused = refused; c.state = .ended(text); c.free(); c.onEnd() }
            },
            frame: { u in
                let c = Unmanaged<RDPController>.fromOpaque(u!).takeUnretainedValue()
                if c.framePending.raise() { RDPController.main(u) { $0.framePending.lower(); $0.view.needsDisplay = true } }
            },
            cursor: { u, pixels, w, h, x, y in
                let data = pixels.map { Data(bytes: $0, count: Int(w * h * 4)) }
                RDPController.main(u) { $0.screen.setCursor(data, Int(w), Int(h), NSPoint(x: Int(x), y: Int(y))) }
            },
            clipboard: { u, text in
                let s = String(cString: text!).replacingOccurrences(of: "\r\n", with: "\n")
                RDPController.main(u) { $0.received(clipboard: s) }
            },
            certificate: { u, _, subject, issuer, print, changed in
                let c = Unmanaged<RDPController>.fromOpaque(u!).takeUnretainedValue()
                let text = "Sujet : \(string(subject))\nÉmetteur : \(string(issuer))\nEmpreinte : \(string(print))"
                return ask {
                        confirm(changed ? "Le certificat de ce serveur a changé" : "Certificat du serveur non vérifié",
                                (changed ? "Quelqu'un intercepte peut-être la connexion. N'acceptez que si ce changement est attendu.\n\n" : "") + "Serveur : \(c.session.host)\n" + text,
                                action: "Faire confiance") ? 1 : 0
                }
            },
            credentials: { _, user, gateway, name, password in
                let current = string(user)
                let answer = ask { askCredentials(gateway ? "Passerelle RDP" : "Connexion RDP", "Identifiants Windows", user: current) }
                guard let answer else { return false }
                name!.pointee = strdup(answer.0); password!.pointee = strdup(answer.1)
                return true
            })
        var argv = (["passerelle"] + args).map { strdup($0) }
        defer { argv.forEach { Darwin.free($0) } }
        var error: UnsafePointer<CChar>?
        handle = crdp_start(callbacks, Int32(argv.count), &argv, password, config.path, &error)
        if handle == nil { me.release(); throw CommandError(string(error)) }
    }

    override func stop() { free() }
    private func free() {
        guard let h = handle else { return }
        handle = nil
        // Attend la fin du fil réseau, donc jamais sur le fil principal.
        nonisolated(unsafe) let p = h
        DispatchQueue.global().async { crdp_free(p) }
    }

    override func pushClipboard() {
        guard let handle, clipboardChanged() else { return }
        let board = NSPasteboard.general
        crdp_set_clipboard(handle, board.string(forType: .string)?.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\n", with: "\r\n"))
    }

    override func sendCtrlAltDel() {
        guard let handle else { return }
        for (code, down) in [(0x1D, true), (0x38, true), (0x153, true), (0x153, false), (0x38, false), (0x1D, false)] as [(UInt32, Bool)] { crdp_scancode(handle, code, down) }
    }

    nonisolated private static func main(_ u: UnsafeMutableRawPointer?, _ work: @escaping @MainActor (RDPController) -> Void) {
        let c = Unmanaged<RDPController>.fromOpaque(u!).takeUnretainedValue()
        DispatchQueue.main.async { work(c) }
    }
}

private func string(_ p: UnsafePointer<CChar>?) -> String { p.map { String(cString: $0) } ?? "" }

final class RDPView: DesktopView {
    private weak var rdp: RDPController? { controller as? RDPController }
    private var resize: DispatchWorkItem?
    private var wheel = CGFloat(0)
    private var handle: OpaquePointer? { rdp?.handle }

    override var isLive: Bool { handle != nil }
    static let french = Locale.current.language.languageCode?.identifier == "fr"
    private var unicode: Bool { handle.map { crdp_accepts_unicode($0) } ?? false }
    override var acceptsText: Bool { unicode || Self.french }
    override func frameImage() -> (data: Data, width: Int, height: Int, stride: Int)? {
        guard let handle else { return nil }
        var w: Int32 = 0, h: Int32 = 0, stride: Int32 = 0
        guard let p = crdp_lock(handle, &w, &h, &stride) else { return nil }
        defer { crdp_unlock(handle) }
        return (Data(bytes: p, count: Int(stride) * Int(h)), Int(w), Int(h), Int(stride))
    }

    override func setFrameSize(_ s: NSSize) { super.setFrameSize(s); updateSize() }
    func updateSize() {
        resize?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self, let handle, controller?.session.resolution.isEmpty == true, bounds.width > 200, bounds.height > 200 else { return }
            let k = window?.backingScaleFactor ?? 2, zoom = controller?.session.zoom ?? 0
            crdp_resize(handle, Int32(bounds.width * k), Int32(bounds.height * k), Int32(zoom > 0 ? zoom : Int(k * 100)))
        }
        resize = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3, execute: work)
    }

    override func mouse(_ e: NSEvent, _ action: MouseAction) {
        switch action {
        case .move: post(e, 0x0800)
        case .button(let n, let down):
            let d: UInt16 = down ? 0x8000 : 0
            switch n {
            case 0: post(e, 0x1000 | d)
            case 1: post(e, 0x2000 | d)
            case 2: post(e, 0x4000 | d)
            case 3: post(e, 0x0001 | d, extended: true)
            case 4: post(e, 0x0002 | d, extended: true)
            default: break
            }
        case .wheel(let dx, let dy):
            let vertical = abs(dy) >= abs(dx)
            wheel += (vertical ? dy : -dx) * (e.hasPreciseScrollingDeltas ? 3 : 40)
            let step = Int(min(max(wheel, -255), 255))
            guard abs(step) >= 10 else { return }
            wheel -= CGFloat(step)
            post(e, (vertical ? 0x0200 : 0x0400) | (step < 0 ? 0x0100 | UInt16(256 + step) : UInt16(step)))
        }
    }
    private func post(_ e: NSEvent, _ flags: UInt16, extended: Bool = false) {
        if let handle, let p = position(e) { crdp_mouse(handle, flags, Int32(p.x), Int32(p.y), extended) }
    }

    override func send(modifier m: Modifier, _ down: Bool) {
        guard let handle else { return }
        let code: UInt32 = switch m { case .shift: 0x2A; case .control: 0x1D; case .alt: 0x38; case .altGr: 0x138 }
        crdp_scancode(handle, code, down)
    }
    override func send(key code: UInt16, _ characters: String, _ down: Bool, isRepeat: Bool) { if let handle { crdp_key(handle, code, down, isRepeat) } }
    override func send(text: String) {
        guard let handle else { return }
        if unicode { text.utf16.forEach { crdp_unicode(handle, $0) }; return }
        let shift = held.contains(.shift)
        for k in text.flatMap(PCKeyboard.french) {
            // Le Mac et le PC n'utilisent pas Maj pour les mêmes signes.
            if k.shift != shift { crdp_scancode(handle, 0x2A, k.shift) }
            if k.altGr { crdp_scancode(handle, 0x138, true) }
            crdp_scancode(handle, k.code, true); crdp_scancode(handle, k.code, false)
            if k.altGr { crdp_scancode(handle, 0x138, false) }
            if k.shift != shift { crdp_scancode(handle, 0x2A, shift) }
        }
    }
}
