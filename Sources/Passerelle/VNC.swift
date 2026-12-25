import AppKit
import PasserelleCore

/// Une connexion VNC affichée dans un onglet.
@MainActor final class VNCController: DesktopController {
    @ObservationIgnored fileprivate var client: RFBClient?
    @ObservationIgnored private let framePending = Pending()

    /// Écran X11 intégré : prise locale, et taille de l'onglet suivie.
    @ObservationIgnored let socket: String?
    init(_ session: Session, socket: String? = nil) { self.socket = socket; super.init(session, VNCView()) }

    override func start(password: String?, through localPort: Int?) throws {
        try session.validate()
        let session = session, pending = framePending
        let main: @Sendable (_ work: @escaping @MainActor @Sendable (VNCController) -> Void) -> Void = { work in DispatchQueue.main.async { [weak self] in if let self { work(self) } } }
        let c = RFBClient(events: .init(
            connected: { _ in main { $0.state = .connected; $0.pushClipboard(); ($0.view as? VNCView)?.fit() } },
            frame: { if pending.raise() { main { $0.framePending.lower(); $0.view.needsDisplay = true } } },
            cursor: { data, w, h, x, y in main { $0.view.setCursor(w > 0 ? data : nil, w > 0 ? w : 1, h, NSPoint(x: x, y: y)) } },
            clipboard: { text in main { $0.received(clipboard: text) } },
            credentials: { needsUser in
                if let password, !needsUser || !session.user.isEmpty { return (session.user, password) }
                return ask { askCredentials("Connexion VNC", session.host, user: needsUser ? session.user : nil) }.map { (user: $0.0, password: $0.1) }
            },
            ended: { message in main { $0.client = nil; $0.state = .ended(message); $0.onEnd() } }))
        client = c; c.socketPath = socket
        c.start(host: localPort == nil ? session.host : "127.0.0.1", port: localPort ?? session.port ?? 5900)
    }
    override func stop() { client?.stop() }
    override func pushClipboard() {
        if let client, !session.viewOnly, clipboardChanged(), let s = NSPasteboard.general.string(forType: .string) { client.setClipboard(s) }
    }
    override func sendCtrlAltDel() {
        for (k, down) in [(0xFFE3, true), (0xFFE9, true), (0xFFFF, true), (0xFFFF, false), (0xFFE9, false), (0xFFE3, false)] as [(UInt32, Bool)] { client?.key(k, down) }
    }
}

final class VNCView: DesktopView {
    private var client: RFBClient? { (controller as? VNCController)?.client }
    private var writable: Bool { controller?.session.viewOnly == false }
    private var buttons: UInt8 = 0
    private var wheel = CGFloat(0)
    private var resize: DispatchWorkItem?

    override func setFrameSize(_ s: NSSize) { super.setFrameSize(s); fit() }
    /// Un point du Mac vaut un pixel X11. Attend la fin du geste.
    func fit() {
        guard (controller as? VNCController)?.socket != nil, bounds.width > 100, bounds.height > 100 else { return }
        resize?.cancel()
        let work = DispatchWorkItem { [weak self] in if let self { client?.setSize(Int(bounds.width), Int(bounds.height)) } }
        resize = work; DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: work)
    }

    override var isLive: Bool { client != nil && writable && controller?.state == .connected }
    override func frameImage() -> (data: Data, width: Int, height: Int, stride: Int)? {
        client.map { let s = $0.snapshot(); return (s.data, s.width, s.height, s.width * 4) }
    }

    override func mouse(_ e: NSEvent, _ action: MouseAction) {
        guard isLive, let client, let p = position(e) else { return }
        switch action {
        case .move: break
        case .button(let n, let down):
            // Gauche, milieu, droite : bits 0, 1, 2.
            guard let bit = [0: UInt8(1), 1: 4, 2: 2][n] else { return }
            if down { buttons |= bit } else { buttons &= ~bit }
        case .wheel(_, let dy):
            // Chaque cran est un appui bref sur le bouton 4 (haut) ou 5 (bas).
            wheel += dy / (e.hasPreciseScrollingDeltas ? 12 : 1)
            let n = Int(wheel); wheel -= CGFloat(n)
            for _ in 0..<min(abs(n), 10) { client.pointer(buttons | (n > 0 ? 8 : 16), p.x, p.y); client.pointer(buttons, p.x, p.y) }
            return
        }
        client.pointer(buttons, p.x, p.y)
    }

    /// Codes X11 des touches sans caractère.
    private static let keys: [UInt16: UInt32] = [36: 0xFF0D, 76: 0xFF8D, 48: 0xFF09, 49: 0x20, 51: 0xFF08, 53: 0xFF1B, 117: 0xFFFF, 115: 0xFF50, 119: 0xFF57, 116: 0xFF55, 121: 0xFF56,
        123: 0xFF51, 126: 0xFF52, 124: 0xFF53, 125: 0xFF54, 122: 0xFFBE, 120: 0xFFBF, 99: 0xFFC0, 118: 0xFFC1, 96: 0xFFC2, 97: 0xFFC3, 98: 0xFFC4, 100: 0xFFC5, 101: 0xFFC6, 109: 0xFFC7, 103: 0xFFC8, 111: 0xFFC9, 114: 0xFF63]
    override func send(modifier m: Modifier, _ down: Bool) {
        let code: UInt32 = switch m { case .shift: 0xFFE1; case .control: 0xFFE3; case .alt: 0xFFE9; case .altGr: 0xFE03 }
        client?.key(code, down)
    }
    override func send(key code: UInt16, _ characters: String, _ down: Bool, isRepeat: Bool) {
        if let k = Self.keys[code] ?? characters.unicodeScalars.first.map(RFBClient.keysym) { client?.key(k, down) }
    }
    override func send(text: String) { for u in text.unicodeScalars { client?.key(RFBClient.keysym(u), true); client?.key(RFBClient.keysym(u), false) } }
}
