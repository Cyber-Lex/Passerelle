import Darwin
import Foundation

/// Journal local de la vie de l'application. N'y écrire ni nom d'hôte, ni utilisateur, ni texte de terminal.
public final class Diagnostics: @unchecked Sendable {
    public static let shared = Diagnostics(folder: .libraryDirectory.appending(path: "Logs/Passerelle"))
    public let url: URL
    private let marker: URL, queue = DispatchQueue(label: "diagnostic")
    /// Descripteur lu par le gestionnaire de signal, qui ne peut rien allouer.
    nonisolated(unsafe) fileprivate static var fd: Int32 = -1
    nonisolated(unsafe) fileprivate static var closed = false
    nonisolated(unsafe) private static var sources: [DispatchSourceSignal] = []
    private var fd: Int32 = -1

    public init(folder: URL) { url = folder.appending(path: "diagnostic.log"); marker = folder.appending(path: "en-cours") }

    /// Rend vrai si l'exécution précédente ne s'est pas terminée normalement.
    public func start(_ about: String) -> Bool {
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true, attributes: [.posixPermissions: 0o700])
        // Un seul ancien journal est gardé.
        if let n = try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int, n > 1 << 20 { rename(url.path, url.path + ".1") }
        fd = open(url.path, O_WRONLY | O_APPEND | O_CREAT | O_CLOEXEC, 0o600)
        let old = (try? String(contentsOf: marker, encoding: .utf8)).flatMap { pid_t($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
        // Une autre fenêtre de l'application peut encore tourner.
        let alive = old.map { $0 != getpid() && kill($0, 0) == 0 } ?? false, crashed = old != nil && !alive
        if crashed { log("La précédente exécution (\(old!)) ne s'est pas terminée normalement") }
        log("DÉBUT \(about), macOS \(ProcessInfo.processInfo.operatingSystemVersionString)")
        try? "\(getpid())".write(to: marker, atomically: true, encoding: .utf8)
        return crashed
    }
    public func log(_ text: String) {
        let line = "\(Date.now.formatted(.iso8601)) [\(getpid())] \(text.replacingOccurrences(of: "\n", with: " | "))\n"
        queue.sync { if fd >= 0 { _ = line.withCString { write(fd, $0, strlen($0)) } } }
    }
    /// Fin voulue : quitter, fermeture de la dernière fenêtre, arrêt du Mac.
    public func end(_ why: String) { if Self.closed, self === Self.shared { return }; Self.closed = true; log("FIN \(why)"); try? FileManager.default.removeItem(at: marker) }

    /// Note les plantages, les demandes d'arrêt et les sorties directes. macOS écrit toujours son propre rapport ensuite.
    public func watch() {
        Self.fd = fd
        var frames = [UnsafeMutableRawPointer?](repeating: nil, count: 2); backtrace(&frames, 2)   // charge la bibliothèque avant tout plantage
        for s in [SIGSEGV, SIGABRT, SIGBUS, SIGILL, SIGTRAP, SIGFPE] {
            var a = sigaction(); a.__sigaction_u.__sa_handler = onCrash; a.sa_flags = Int32(bitPattern: UInt32(SA_RESETHAND)); sigaction(s, &a, nil)
        }
        for s in [SIGTERM, SIGHUP, SIGINT] {
            // Un gestionnaire vide et non SIG_IGN : ssh et les autres programmes lancés hériteraient de l'indifférence au signal.
            signal(s) { _ in }
            let src = DispatchSource.makeSignalSource(signal: s, queue: .global()); Self.sources.append(src)
            src.setEventHandler { [self] in end("arrêt demandé par le signal \(s)"); signal(s, SIG_DFL); kill(getpid(), s) }
            src.resume()
        }
        NSSetUncaughtExceptionHandler { e in Diagnostics.shared.log("EXCEPTION \(e.name.rawValue) | " + e.callStackSymbols.prefix(25).joined(separator: " | ")) }
        atexit { if !Diagnostics.closed { Diagnostics.shared.log("SORTIE directe par exit()") } }
    }
}

/// Rien ici n'alloue de mémoire : le tas peut être abîmé.
private func onCrash(_ s: Int32) {
    let fd = Diagnostics.fd
    withUnsafeTemporaryAllocation(of: UInt8.self, capacity: 24) { b in
        let text: StaticString = "PLANTAGE signal "
        write(fd, text.utf8Start, text.utf8CodeUnitCount)
        b[0] = UInt8(48 + s / 10); b[1] = UInt8(48 + s % 10); b[2] = 10; write(fd, b.baseAddress, 3)
    }
    withUnsafeTemporaryAllocation(of: UnsafeMutableRawPointer?.self, capacity: 48) { f in let n = backtrace(f.baseAddress!, 48); backtrace_symbols_fd(f.baseAddress!, n, fd) }
    raise(s)
}
