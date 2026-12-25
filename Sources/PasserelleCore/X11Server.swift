import Foundation

/// Écran X11 intégré : le serveur X de TigerVNC, sans fenêtre propre, montré dans un onglet par notre client VNC.
/// Tout passe par des prises locales dans un dossier privé : rien n'est ouvert sur le réseau.
@MainActor public final class X11Server {
    public let display: String, socket: String
    /// À donner à ssh à la place de « xauth » (XAuthLocation) : rend le jeton d'accès à l'écran.
    public let xauth: String
    /// Nombre de fenêtres ouvertes par les programmes.
    public var windowsChanged: (Int) -> Void = { _ in }
    public private(set) var windows = 0
    public var isRunning: Bool { server.isRunning && manager.isRunning }
    private let folder: URL, server: Process, manager: Process, alive: Pipe

    /// `tools` : dossier contenant `bin` et `xkb`.
    public init(tools: URL, width: Int, height: Int) async throws {
        let bin = tools.appending(path: "bin")
        guard FileManager.default.isExecutableFile(atPath: bin.appending(path: "Xvnc").path) else { throw CommandError("L'écran X11 intégré est absent de cette copie de Passerelle.") }
        // Chemin court : une prise Unix est limitée à 104 octets.
        folder = URL(fileURLWithPath: NSTemporaryDirectory()).appending(path: "psl-x" + UUID().uuidString.prefix(8))
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        let auth = folder.appending(path: "jeton"), log = folder.appending(path: "journal"), sock = folder.appending(path: "vnc")
        let key = (0..<16).map { _ in UInt8.random(in: 0...255) }
        try Self.authority(key).write(to: auth); try Data().write(to: log)
        let script = folder.appending(path: "xauth")
        try "#!/bin/sh\necho 'passerelle MIT-MAGIC-COOKIE-1 \(key.map { String(format: "%02x", $0) }.joined())'\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: script.path)
        xauth = script.path; socket = sock.path

        let env = ["PATH": bin.path + ":/usr/bin:/bin", "HOME": NSHomeDirectory(), "XAUTHORITY": auth.path, "TMPDIR": NSTemporaryDirectory()]
        let s = Process(), number = Pipe(), errors = try FileHandle(forWritingTo: log)
        s.executableURL = bin.appending(path: "Xvnc"); s.environment = env
        // Mémoire partagée : impossible à travers ssh, et Mesa (GTK 4) affiche du noir quand il la croit disponible.
        s.arguments = ["-extension", "MIT-SHM", "-displayfd", "1", "-auth", auth.path, "-geometry", Self.size(width, height), "-depth", "24", "-rfbport", "-1", "-rfbunixpath", sock.path, "-rfbunixmode", "0600",
                       "-SecurityTypes", "None", "-xkbdir", tools.appending(path: "xkb").path, "-desktop", "Écran X11", "-dpi", "96"]
        s.standardInput = FileHandle.nullDevice; s.standardOutput = number; s.standardError = errors
        try s.run(); server = s
        let m = Process(), said = Pipe(); alive = Pipe(); manager = m
        do {
            // Le numéro n'arrive qu'une fois l'écran prêt ; la fin du programme donne une ligne vide.
            let n: String = await Task.detached { String(decoding: number.fileHandleForReading.availableData, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines) }.value
            guard Int(n) != nil else { throw CommandError("L'écran X11 n'a pas démarré : \((try? String(contentsOf: log, encoding: .utf8))?.suffix(400) ?? "")") }
            display = ":" + n
            m.executableURL = bin.appending(path: "gestionnaire"); m.arguments = ["\(s.processIdentifier)"]
            m.environment = env.merging(["DISPLAY": display]) { $1 }
            m.standardInput = alive; m.standardOutput = said; m.standardError = errors
            try m.run()
        } catch { s.terminate(); try? FileManager.default.removeItem(at: folder); throw error }
        // Une copie du bout d'écriture gardée par ssh ou un shell empêcherait le gestionnaire de voir notre fin.
        _ = fcntl(alive.fileHandleForWriting.fileDescriptor, F_SETFD, FD_CLOEXEC)
        said.fileHandleForReading.readabilityHandler = { [weak self] h in
            let d = h.availableData
            if d.isEmpty { h.readabilityHandler = nil; return }
            guard let l = String(decoding: d, as: UTF8.self).split(separator: "\n").last(where: { $0.hasPrefix("fenetres ") }), let n = Int(l.dropFirst(9)) else { return }
            Task { @MainActor in if let self, self.windows != n { self.windows = n; self.windowsChanged(n) } }
        }
    }
    nonisolated static func size(_ w: Int, _ h: Int) -> String { "\(min(max(w, 320), 8192))x\(min(max(h, 240), 8192))" }
    /// Une entrée au format Xauthority, valable pour toute adresse (famille 0xFFFF).
    nonisolated static func authority(_ key: [UInt8]) -> Data {
        func field(_ b: [UInt8]) -> [UInt8] { [UInt8(b.count >> 8), UInt8(b.count & 255)] + b }
        return Data([0xFF, 0xFF] + field([]) + field([]) + field(Array("MIT-MAGIC-COOKIE-1".utf8)) + field(key))
    }
    public func stop() {
        try? alive.fileHandleForWriting.close()     // le gestionnaire arrête le serveur
        if server.isRunning { server.terminate() }
        try? FileManager.default.removeItem(at: folder)
    }
}
